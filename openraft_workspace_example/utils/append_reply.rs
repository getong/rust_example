use openraft::{
  RaftTypeConfig,
  alias::{LogIdOf, VoteOf},
  raft::{AppendError, AppendResult, ConflictHint},
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(bound = "")]
pub enum AppendReply<C>
where
  C: RaftTypeConfig,
{
  Accepted(Option<LogIdOf<C>>),
  Conflict {
    log_id: LogIdOf<C>,
    hint: Option<Vec<LogIdOf<C>>>,
  },
  HigherVote(VoteOf<C>),
}

impl<C> From<AppendResult<C>> for AppendReply<C>
where
  C: RaftTypeConfig,
{
  fn from(result: AppendResult<C>) -> Self {
    match result {
      Ok(log_id) => Self::Accepted(log_id),
      Err(AppendError::Conflict { log_id, hint }) => Self::Conflict {
        log_id,
        hint: hint.map(|hint| hint.log_ids),
      },
      Err(AppendError::HigherVote(vote)) => Self::HigherVote(vote),
    }
  }
}

impl<C> From<AppendReply<C>> for AppendResult<C>
where
  C: RaftTypeConfig,
{
  fn from(reply: AppendReply<C>) -> Self {
    match reply {
      AppendReply::Accepted(log_id) => Ok(log_id),
      AppendReply::Conflict { log_id, hint } => Err(AppendError::Conflict {
        log_id,
        hint: hint.map(ConflictHint::new),
      }),
      AppendReply::HigherVote(vote) => Err(AppendError::HigherVote(vote)),
    }
  }
}
