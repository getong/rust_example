use openraft::raft::StreamAppendError;

use crate::{
  pb,
  typ::{AppendResult, StreamAppendResult},
};

impl From<AppendResult> for pb::AppendEntriesResponse {
  fn from(result: AppendResult) -> Self {
    result.map_err(StreamAppendError::from).into()
  }
}

impl From<StreamAppendResult> for pb::AppendEntriesResponse {
  fn from(result: StreamAppendResult) -> Self {
    match result {
      Ok(Some(log_id)) => pb::AppendEntriesResponse {
        rejected_by: None,
        conflict: false,
        last_log_id: Some(log_id.into()),
      },
      Ok(None) => pb::AppendEntriesResponse {
        rejected_by: None,
        conflict: false,
        last_log_id: None,
      },
      Err(StreamAppendError::Conflict(log_id)) => pb::AppendEntriesResponse {
        rejected_by: None,
        conflict: true,
        last_log_id: Some(log_id.into()),
      },
      Err(StreamAppendError::HigherVote(vote)) => pb::AppendEntriesResponse {
        rejected_by: Some(vote),
        conflict: false,
        last_log_id: None,
      },
    }
  }
}
