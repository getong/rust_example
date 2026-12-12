use std::sync::Arc;

use iroh::{
  Endpoint,
  endpoint::{Builder, presets::Preset},
};
use rustls::crypto::{CryptoProvider, aws_lc_rs};

pub fn endpoint_builder(preset: impl Preset) -> Builder {
  let provider = CryptoProvider {
    kx_groups: vec![aws_lc_rs::kx_group::X25519MLKEM768],
    ..aws_lc_rs::default_provider()
  };
  Endpoint::builder(preset)
    .crypto_provider(Arc::new(provider))
    .keylog(false)
    .max_tls_tickets(0)
}
