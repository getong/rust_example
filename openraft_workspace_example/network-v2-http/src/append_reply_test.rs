use openraft::{
  Vote,
  alias::LogIdOf,
  impls::leader_id_adv::LeaderId,
  raft::{AppendError, AppendResult, ConflictHint},
  vote::RaftLeaderId,
};

use crate::AppendReply;

openraft::declare_raft_types!(TestConfig);
openraft::declare_raft_types!(StringConfig: NodeId = String);

fn log_id(term: u64, index: u64) -> LogIdOf<TestConfig> {
  LogIdOf::<TestConfig>::new(LeaderId::new(term, 1), index)
}

#[test]
fn append_results_preserve_log_ids_votes_and_conflict_hints() -> Result<(), serde_json::Error> {
  let committed = log_id(1, 2);
  let tail = log_id(2, 5);
  let mut results: Vec<AppendResult<TestConfig>> = vec![
    Ok(None),
    Ok(Some(tail)),
    Err(AppendError::HigherVote(Vote::new(3, 2))),
  ];

  for hint in [None, Some(vec![]), Some(vec![committed, tail])] {
    results.push(Err(AppendError::Conflict {
      log_id: log_id(2, 7),
      hint: hint.map(ConflictHint::new),
    }));
  }

  for expected in results {
    let reply = AppendReply::from(expected.clone());
    let json = serde_json::to_string(&reply)?;
    let decoded: AppendReply<TestConfig> = serde_json::from_str(&json)?;
    let actual: AppendResult<TestConfig> = decoded.into();
    assert_eq!(expected, actual);
  }
  Ok(())
}

#[test]
fn append_replies_support_string_node_ids() -> Result<(), serde_json::Error> {
  let log_id = LogIdOf::<StringConfig>::new(LeaderId::new(2, "leader".to_string()), 7);
  let results: Vec<AppendResult<StringConfig>> = vec![
    Ok(Some(log_id.clone())),
    Err(AppendError::Conflict {
      log_id: log_id.clone(),
      hint: Some(ConflictHint::new(vec![log_id])),
    }),
    Err(AppendError::HigherVote(Vote::new(
      3,
      "follower".to_string(),
    ))),
  ];

  for expected in results {
    let json = serde_json::to_string(&AppendReply::from(expected.clone()))?;
    let decoded: AppendReply<StringConfig> = serde_json::from_str(&json)?;
    let actual: AppendResult<StringConfig> = decoded.into();
    assert_eq!(expected, actual);
  }
  Ok(())
}
