use std::{
  borrow::Cow,
  collections::HashMap,
  path::Path,
  time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, bail, ensure};
use libp2p::{
  Multiaddr, PeerId, identity,
  kad::{
    ProviderRecord, Record, RecordKey,
    store::{self, MemoryStoreConfig, RecordStore},
  },
};
use rocksdb::{DB, DBCompressionType, IteratorMode, Options, WriteBatch, WriteOptions};
use serde::{Deserialize, Serialize};

const IDENTITY: &[u8] = b"meta/identity";
const VERSION: &[u8] = b"meta/version";
const RECORD: &[u8] = b"record/";
const PROVIDERS: &[u8] = b"providers/";

pub struct RocksDbStore {
  database: DB,
  local_peer: PeerId,
  config: MemoryStoreConfig,
  records: HashMap<RecordKey, Record>,
  providers: HashMap<RecordKey, Vec<ProviderRecord>>,
  failure: Option<anyhow::Error>,
}

#[derive(Serialize, Deserialize)]
struct StoredRecord {
  value: Vec<u8>,
  publisher: Option<Vec<u8>>,
  expires: Option<Duration>,
}

#[derive(Serialize, Deserialize)]
struct StoredProvider {
  provider: Vec<u8>,
  addresses: Vec<Vec<u8>>,
  expires: Option<Duration>,
}

impl RocksDbStore {
  pub fn open(path: &Path) -> Result<(identity::Keypair, Self)> {
    let mut directory = std::fs::DirBuilder::new();
    directory.recursive(true);
    #[cfg(unix)]
    {
      use std::os::unix::fs::DirBuilderExt;
      directory.mode(0o700);
    }
    directory
      .create(path)
      .with_context(|| format!("create data directory {}", path.display()))?;
    let mut options = Options::default();
    options.create_if_missing(true);
    options.set_compression_type(DBCompressionType::None);
    let database = DB::open(&options, path).with_context(|| {
      format!(
        "open RocksDB at {} (one process per directory)",
        path.display()
      )
    })?;
    let identity = match database.get(IDENTITY).context("read node identity")? {
      Some(bytes) => {
        ensure!(
          database.get(VERSION)?.as_deref() == Some(b"1"),
          "unsupported database version"
        );
        identity::Keypair::from_protobuf_encoding(&bytes).context("decode stored node identity")?
      }
      None => {
        ensure!(
          database
            .iterator(IteratorMode::Start)
            .next()
            .transpose()?
            .is_none(),
          "database contains data but has no node identity"
        );
        let identity = identity::Keypair::generate_ed25519();
        let mut batch = WriteBatch::default();
        batch.put(IDENTITY, identity.to_protobuf_encoding()?);
        batch.put(VERSION, b"1");
        database
          .write_opt(batch, &sync_options())
          .context("persist node identity")?;
        identity
      }
    };
    let mut store = Self {
      database,
      local_peer: identity.public().to_peer_id(),
      config: MemoryStoreConfig::default(),
      records: HashMap::new(),
      providers: HashMap::new(),
      failure: None,
    };
    store.restore().context("restore Kademlia records")?;
    Ok((identity, store))
  }

  fn restore(&mut self) -> Result<()> {
    let mut cleanup = WriteBatch::default();
    for entry in self.database.iterator(IteratorMode::Start) {
      let (key, value) = entry.context("read RocksDB entry")?;
      if let Some(bytes) = key.strip_prefix(RECORD) {
        let stored: StoredRecord = serde_json::from_slice(&value).context("decode record")?;
        let record = Record {
          key: RecordKey::from(bytes.to_vec()),
          value: stored.value,
          publisher: stored
            .publisher
            .map(|bytes| PeerId::from_bytes(&bytes))
            .transpose()?,
          expires: restore_expiration(stored.expires)?,
        };
        if record.is_expired(Instant::now()) {
          cleanup.delete(&key);
        } else {
          ensure!(
            record.value.len() < self.config.max_value_bytes,
            "stored record exceeds size limit"
          );
          self.records.insert(record.key.clone(), record);
        }
      } else if let Some(bytes) = key.strip_prefix(PROVIDERS) {
        let stored: Vec<StoredProvider> =
          serde_json::from_slice(&value).context("decode providers")?;
        let record_key = RecordKey::from(bytes.to_vec());
        let mut providers = Vec::new();
        for provider in stored {
          let record = ProviderRecord {
            key: record_key.clone(),
            provider: PeerId::from_bytes(&provider.provider)?,
            addresses: provider
              .addresses
              .into_iter()
              .map(Multiaddr::try_from)
              .collect::<Result<_, _>>()?,
            expires: restore_expiration(provider.expires)?,
          };
          if !record.is_expired(Instant::now()) {
            providers.push(record);
          }
        }
        ensure!(
          providers.len() <= self.config.max_providers_per_key,
          "too many stored providers for a key"
        );
        if providers.is_empty() {
          cleanup.delete(&key);
        } else {
          cleanup.put(&key, encode_providers(&providers)?);
          self.providers.insert(record_key, providers);
        }
      } else if key.as_ref() != IDENTITY && key.as_ref() != VERSION {
        bail!("unknown RocksDB entry");
      }
    }
    ensure!(
      self.records.len() <= self.config.max_records,
      "too many stored records"
    );
    ensure!(
      self.providers.len() <= self.config.max_provided_keys,
      "too many stored provider keys"
    );
    self
      .database
      .write_opt(cleanup, &sync_options())
      .context("clean expired records")?;
    Ok(())
  }

  pub fn check_health(&self) -> Result<()> {
    match &self.failure {
      Some(error) => bail!("Kademlia persistence failed: {error:#}"),
      None => Ok(()),
    }
  }

  pub fn flush(&self) -> Result<()> {
    let wal = self.database.flush_wal(true).context("sync Kademlia WAL");
    let data = self.database.flush().context("flush Kademlia RocksDB");
    self.check_health().and(wal).and(data)
  }

  fn persist(&mut self, operation: impl FnOnce(&DB) -> Result<()>) -> bool {
    if self.failure.is_some() {
      return false;
    }
    match operation(&self.database) {
      Ok(()) => true,
      Err(error) => {
        self.failure = Some(error);
        false
      }
    }
  }
}

impl RecordStore for RocksDbStore {
  type RecordsIter<'a> = std::vec::IntoIter<Cow<'a, Record>>;
  type ProvidedIter<'a> = std::vec::IntoIter<Cow<'a, ProviderRecord>>;

  fn get(&self, key: &RecordKey) -> Option<Cow<'_, Record>> {
    self.records.get(key).map(Cow::Borrowed)
  }

  fn put(&mut self, record: Record) -> store::Result<()> {
    if record.value.len() >= self.config.max_value_bytes {
      return Err(store::Error::ValueTooLarge);
    }
    if !self.records.contains_key(&record.key) && self.records.len() >= self.config.max_records {
      return Err(store::Error::MaxRecords);
    }
    if !self.persist(|database| {
      let stored = StoredRecord {
        value: record.value.clone(),
        publisher: record.publisher.map(|peer| peer.to_bytes()),
        expires: persist_expiration(record.expires)?,
      };
      database
        .put_opt(
          database_key(RECORD, &record.key),
          serde_json::to_vec(&stored)?,
          &sync_options(),
        )
        .context("persist record")
    }) {
      return Err(store::Error::MaxRecords);
    }
    self.records.insert(record.key.clone(), record);
    Ok(())
  }

  fn remove(&mut self, key: &RecordKey) {
    if self.persist(|database| {
      database
        .delete_opt(database_key(RECORD, key), &sync_options())
        .context("remove record")
    }) {
      self.records.remove(key);
    }
  }

  fn records(&self) -> Self::RecordsIter<'_> {
    self
      .records
      .values()
      .map(Cow::Borrowed)
      .collect::<Vec<_>>()
      .into_iter()
  }

  fn add_provider(&mut self, record: ProviderRecord) -> store::Result<()> {
    if !self.providers.contains_key(&record.key)
      && self.providers.len() >= self.config.max_provided_keys
    {
      return Err(store::Error::MaxProvidedKeys);
    }
    let mut providers = self.providers.get(&record.key).cloned().unwrap_or_default();
    if let Some(existing) = providers
      .iter_mut()
      .find(|provider| provider.provider == record.provider)
    {
      *existing = record.clone();
    } else if providers.len() < self.config.max_providers_per_key {
      providers.push(record.clone());
    } else {
      return Ok(());
    }
    if !self.persist(|database| {
      database
        .put_opt(
          database_key(PROVIDERS, &record.key),
          encode_providers(&providers)?,
          &sync_options(),
        )
        .context("persist providers")
    }) {
      return Err(store::Error::MaxProvidedKeys);
    }
    self.providers.insert(record.key, providers);
    Ok(())
  }

  fn providers(&self, key: &RecordKey) -> Vec<ProviderRecord> {
    self.providers.get(key).cloned().unwrap_or_default()
  }

  fn provided(&self) -> Self::ProvidedIter<'_> {
    self
      .providers
      .values()
      .flatten()
      .filter(|record| record.provider == self.local_peer)
      .map(Cow::Borrowed)
      .collect::<Vec<_>>()
      .into_iter()
  }

  fn remove_provider(&mut self, key: &RecordKey, peer: &PeerId) {
    let Some(mut providers) = self.providers.get(key).cloned() else {
      return;
    };
    providers.retain(|provider| &provider.provider != peer);
    if self.persist(|database| {
      if providers.is_empty() {
        database
          .delete_opt(database_key(PROVIDERS, key), &sync_options())
          .context("remove provider key")
      } else {
        database
          .put_opt(
            database_key(PROVIDERS, key),
            encode_providers(&providers)?,
            &sync_options(),
          )
          .context("remove provider")
      }
    }) {
      if providers.is_empty() {
        self.providers.remove(key);
      } else {
        self.providers.insert(key.clone(), providers);
      }
    }
  }
}

fn sync_options() -> WriteOptions {
  let mut options = WriteOptions::default();
  options.set_sync(true);
  options
}

fn database_key(prefix: &[u8], key: &RecordKey) -> Vec<u8> {
  [prefix, key.as_ref()].concat()
}

fn persist_expiration(expires: Option<Instant>) -> Result<Option<Duration>> {
  expires
    .map(|deadline| {
      SystemTime::now()
        .checked_add(deadline.saturating_duration_since(Instant::now()))
        .context("expiration exceeds wall clock range")?
        .duration_since(UNIX_EPOCH)
        .context("wall clock before Unix epoch")
    })
    .transpose()
}

fn restore_expiration(expires: Option<Duration>) -> Result<Option<Instant>> {
  expires
    .map(|deadline| {
      let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .context("wall clock before Unix epoch")?;
      Instant::now()
        .checked_add(deadline.saturating_sub(now))
        .context("expiration exceeds monotonic clock range")
    })
    .transpose()
}

fn encode_providers(providers: &[ProviderRecord]) -> Result<Vec<u8>> {
  let stored = providers
    .iter()
    .map(|provider| {
      Ok(StoredProvider {
        provider: provider.provider.to_bytes(),
        addresses: provider.addresses.iter().map(Multiaddr::to_vec).collect(),
        expires: persist_expiration(provider.expires)?,
      })
    })
    .collect::<Result<Vec<_>>>()?;
  serde_json::to_vec(&stored).context("encode providers")
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn reopens_identity_records_and_providers_without_explicit_flush() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let (identity, mut store) = RocksDbStore::open(directory.path())?;
    let local = identity.public().to_peer_id();
    let remote = PeerId::random();
    let key = RecordKey::new(&b"key\0/with/binary");
    let record = Record {
      key: key.clone(),
      value: vec![0, 255, 1],
      publisher: Some(local),
      expires: None,
    };
    store.put(record.clone())?;
    let local_provider =
      ProviderRecord::new(key.clone(), local, vec!["/ip4/127.0.0.1/tcp/1234".parse()?]);
    store.add_provider(local_provider.clone())?;
    store.add_provider(ProviderRecord::new(key.clone(), remote, Vec::new()))?;
    drop(store);

    let (restored_identity, store) = RocksDbStore::open(directory.path())?;
    assert_eq!(local, restored_identity.public().to_peer_id());
    assert_eq!(Some(Cow::Borrowed(&record)), store.get(&key));
    assert_eq!(store.records().count(), 1);
    assert_eq!(store.providers(&key).len(), 2);
    assert_eq!(
      store.provided().collect::<Vec<_>>(),
      vec![Cow::Borrowed(&local_provider)]
    );
    Ok(())
  }

  #[test]
  fn updates_and_deletions_survive_restart() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let (_, mut store) = RocksDbStore::open(directory.path())?;
    let key = RecordKey::new(&b"update");
    let removed = RecordKey::new(&b"removed");
    store.put(Record::new(key.clone(), b"old".to_vec()))?;
    store.put(Record::new(key.clone(), b"new".to_vec()))?;
    store.put(Record::new(removed.clone(), b"delete".to_vec()))?;
    store.remove(&removed);
    let local = store.local_peer;
    let remote = PeerId::random();
    store.add_provider(ProviderRecord::new(key.clone(), local, Vec::new()))?;
    store.add_provider(ProviderRecord::new(key.clone(), remote, Vec::new()))?;
    store.add_provider(ProviderRecord::new(
      key.clone(),
      remote,
      vec!["/ip4/127.0.0.1/tcp/4321".parse()?],
    ))?;
    store.remove_provider(&key, &local);
    store.add_provider(ProviderRecord::new(removed.clone(), local, Vec::new()))?;
    store.remove_provider(&removed, &local);
    store.flush()?;
    drop(store);

    let (_, store) = RocksDbStore::open(directory.path())?;
    assert_eq!(
      store.get(&key).context("missing updated record")?.value,
      b"new"
    );
    assert!(store.get(&removed).is_none());
    assert_eq!(store.provided().count(), 0);
    assert!(store.providers(&removed).is_empty());
    assert_eq!(
      store.providers(&key)[0].addresses,
      vec!["/ip4/127.0.0.1/tcp/4321".parse::<Multiaddr>()?]
    );
    Ok(())
  }

  #[test]
  fn restores_deadlines_and_removes_expired_data_from_disk() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let (_, mut store) = RocksDbStore::open(directory.path())?;
    let key = RecordKey::new(&b"expired");
    let live = RecordKey::new(&b"live");
    let deadline = Instant::now() + Duration::from_secs(600);
    store.put(Record {
      key: live.clone(),
      value: Vec::new(),
      publisher: None,
      expires: Some(deadline),
    })?;
    let expired = StoredRecord {
      value: Vec::new(),
      publisher: None,
      expires: Some(Duration::ZERO),
    };
    store
      .database
      .put(database_key(RECORD, &key), serde_json::to_vec(&expired)?)?;
    let providers = vec![StoredProvider {
      provider: store.local_peer.to_bytes(),
      addresses: Vec::new(),
      expires: Some(Duration::ZERO),
    }];
    store.database.put(
      database_key(PROVIDERS, &key),
      serde_json::to_vec(&providers)?,
    )?;
    drop(store);

    let (_, store) = RocksDbStore::open(directory.path())?;
    assert!(store.get(&key).is_none());
    assert!(store.providers(&key).is_empty());
    assert!(store.database.get(database_key(RECORD, &key))?.is_none());
    assert!(store.database.get(database_key(PROVIDERS, &key))?.is_none());
    let restored = store
      .get(&live)
      .context("missing live record")?
      .expires
      .context("missing deadline")?;
    assert!(restored > Instant::now());
    assert!(
      restored
        .duration_since(deadline)
        .max(deadline.duration_since(restored))
        < Duration::from_secs(1)
    );
    Ok(())
  }

  #[test]
  fn rejects_concurrent_open_and_releases_lock_on_drop() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let (_, store) = RocksDbStore::open(directory.path())?;
    assert!(RocksDbStore::open(directory.path()).is_err());
    drop(store);
    RocksDbStore::open(directory.path())?;
    Ok(())
  }

  #[test]
  fn corrupt_data_fails_startup_and_releases_lock() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let (_, store) = RocksDbStore::open(directory.path())?;
    let key = RecordKey::new(&b"corrupt");
    store
      .database
      .put(database_key(RECORD, &key), b"invalid json")?;
    drop(store);
    assert!(RocksDbStore::open(directory.path()).is_err());
    let database = DB::open_default(directory.path())?;
    database.delete(database_key(RECORD, &key))?;
    drop(database);
    RocksDbStore::open(directory.path())?;
    Ok(())
  }

  #[test]
  fn preserves_limits_and_refuses_mutations_after_persistence_failure() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let (_, mut store) = RocksDbStore::open(directory.path())?;
    store.config.max_records = 1;
    store.config.max_provided_keys = 1;
    store.config.max_providers_per_key = 1;
    let key = RecordKey::new(&b"existing");
    let other = RecordKey::new(&b"other");
    store.put(Record::new(key.clone(), b"original".to_vec()))?;
    assert!(matches!(
      store.put(Record::new(other.clone(), Vec::new())),
      Err(store::Error::MaxRecords)
    ));
    store.add_provider(ProviderRecord::new(
      key.clone(),
      store.local_peer,
      Vec::new(),
    ))?;
    store.add_provider(ProviderRecord::new(
      key.clone(),
      PeerId::random(),
      Vec::new(),
    ))?;
    assert_eq!(store.providers(&key).len(), 1);
    assert!(matches!(
      store.add_provider(ProviderRecord::new(other, store.local_peer, Vec::new())),
      Err(store::Error::MaxProvidedKeys)
    ));
    assert!(!store.persist(|_| bail!("injected disk failure")));
    assert!(
      store
        .put(Record::new(key.clone(), b"lost".to_vec()))
        .is_err()
    );
    store.remove(&key);
    assert_eq!(
      store.get(&key).context("original record missing")?.value,
      b"original"
    );
    assert!(store.check_health().is_err());
    assert!(store.flush().is_err());
    Ok(())
  }
}
