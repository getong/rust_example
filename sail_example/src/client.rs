use std::{io::Cursor, time::Duration};

use anyhow::{Context, Result, bail, ensure};
use arrow_array::RecordBatch;
use arrow_ipc::{reader::StreamReader, writer::StreamWriter};
use tonic::{
  Request,
  transport::{Channel, Endpoint},
};
use uuid::Uuid;

use crate::proto::{
  Command, CreateDataFrameViewCommand, ExecutePlanRequest, LocalRelation, Plan, Read, Relation,
  ReleaseSessionRequest, SqlCommand, UserContext, WriteOperation,
  command::CommandType,
  execute_plan_response::ResponseType,
  plan::OpType,
  read::{DataSource, ReadType},
  relation::RelType,
  spark_connect_service_client::SparkConnectServiceClient,
  write_operation::{SaveMode, SaveType},
};

pub struct SailClient {
  service: SparkConnectServiceClient<Channel>,
  session_id: String,
  server_session_id: Option<String>,
  session_started: bool,
  user_context: UserContext,
  timeout: Duration,
}

#[derive(Default)]
struct ExecutionResult {
  batches: Vec<RecordBatch>,
  relation: Option<Relation>,
}

impl SailClient {
  pub async fn connect(endpoint: &str, timeout: Duration) -> Result<Self> {
    let endpoint = match endpoint.strip_prefix("sc://") {
      Some(address) => format!("http://{address}"),
      None => endpoint.to_owned(),
    };
    let channel = Endpoint::from_shared(endpoint.clone())?
      .connect_timeout(Duration::from_secs(5))
      .connect()
      .await
      .with_context(|| format!("连接 Sail 失败：{endpoint}；请先运行 scripts/start-sail.sh"))?;
    Ok(Self {
      service: SparkConnectServiceClient::new(channel).max_decoding_message_size(64 * 1024 * 1024),
      session_id: Uuid::now_v7().to_string(),
      server_session_id: None,
      session_started: false,
      user_context: UserContext {
        user_id: "sail-rust-example".to_owned(),
        user_name: "sail-rust-example".to_owned(),
        ..Default::default()
      },
      timeout,
    })
  }

  pub async fn sql(&mut self, query: &str) -> Result<Vec<RecordBatch>> {
    ensure!(!query.trim().is_empty(), "SQL 不能为空");
    let result = self
      .command(CommandType::SqlCommand(SqlCommand {
        input: Some(sql_relation(query)),
        ..Default::default()
      }))
      .await?;
    match result.relation {
      Some(relation) => Ok(self.execute(OpType::Root(relation)).await?.batches),
      None => Ok(result.batches),
    }
  }

  pub async fn register_file_view(
    &mut self,
    name: &str,
    format: &str,
    path: &str,
    schema: Option<&str>,
  ) -> Result<()> {
    let options = if format == "csv" {
      [("header".to_owned(), "true".to_owned())]
        .into_iter()
        .collect()
    } else {
      Default::default()
    };
    let input = Relation {
      common: None,
      rel_type: Some(RelType::Read(Read {
        read_type: Some(ReadType::DataSource(DataSource {
          format: Some(format.to_owned()),
          schema: schema.map(str::to_owned),
          paths: vec![path.to_owned()],
          options,
          ..Default::default()
        })),
        ..Default::default()
      })),
    };
    self
      .command(CommandType::CreateDataframeView(
        CreateDataFrameViewCommand {
          input: Some(input),
          name: name.to_owned(),
          is_global: false,
          replace: true,
        },
      ))
      .await?;
    Ok(())
  }

  pub async fn register_arrow_view(&mut self, name: &str, batches: &[RecordBatch]) -> Result<()> {
    let first = batches.first().context("至少需要一个 Arrow 批次")?;
    let mut data = Vec::new();
    {
      let mut writer = StreamWriter::try_new(&mut data, &first.schema())?;
      for batch in batches {
        ensure!(
          batch.schema() == first.schema(),
          "Arrow 批次的 schema 必须一致"
        );
        writer.write(batch)?;
      }
      writer.finish()?;
    }
    self
      .command(CommandType::CreateDataframeView(
        CreateDataFrameViewCommand {
          input: Some(Relation {
            common: None,
            rel_type: Some(RelType::LocalRelation(LocalRelation {
              data: Some(data),
              schema: None,
            })),
          }),
          name: name.to_owned(),
          is_global: false,
          replace: true,
        },
      ))
      .await?;
    Ok(())
  }

  pub async fn write_parquet(&mut self, query: &str, path: &str, overwrite: bool) -> Result<()> {
    self
      .write_parquet_partitioned(query, path, &[], overwrite)
      .await
  }

  pub async fn write_parquet_partitioned(
    &mut self,
    query: &str,
    path: &str,
    partition_columns: &[&str],
    overwrite: bool,
  ) -> Result<()> {
    self
      .command(CommandType::WriteOperation(WriteOperation {
        input: Some(sql_relation(query)),
        source: Some("parquet".to_owned()),
        save_type: Some(SaveType::Path(path.to_owned())),
        partitioning_columns: partition_columns
          .iter()
          .map(|column| (*column).to_owned())
          .collect(),
        mode: if overwrite {
          SaveMode::Overwrite
        } else {
          SaveMode::ErrorIfExists
        } as i32,
        ..Default::default()
      }))
      .await?;
    Ok(())
  }

  pub async fn close(&mut self) -> Result<()> {
    if !self.session_started {
      return Ok(());
    }
    let mut request = Request::new(ReleaseSessionRequest {
      session_id: self.session_id.clone(),
      user_context: Some(self.user_context.clone()),
      client_type: Some("sail-rust-example".to_owned()),
      allow_reconnect: false,
    });
    request.set_timeout(Duration::from_secs(5));
    tokio::time::timeout(
      Duration::from_secs(5),
      self.service.release_session(request),
    )
    .await
    .context("释放 Sail 会话超时")?
    .context("释放 Sail 会话失败")?;
    self.server_session_id = None;
    self.session_started = false;
    Ok(())
  }

  async fn command(&mut self, command_type: CommandType) -> Result<ExecutionResult> {
    self
      .execute(OpType::Command(Command {
        command_type: Some(command_type),
      }))
      .await
  }

  async fn execute(&mut self, operation: OpType) -> Result<ExecutionResult> {
    tokio::time::timeout(self.timeout, self.execute_inner(operation))
      .await
      .context("Sail 请求超时，可通过 --timeout-secs 调整")?
  }

  async fn execute_inner(&mut self, operation: OpType) -> Result<ExecutionResult> {
    let operation_id = Uuid::now_v7().to_string();
    let mut request = Request::new(ExecutePlanRequest {
      session_id: self.session_id.clone(),
      user_context: Some(self.user_context.clone()),
      operation_id: Some(operation_id.clone()),
      client_observed_server_side_session_id: self.server_session_id.clone(),
      client_type: Some("sail-rust-example".to_owned()),
      plan: Some(Plan {
        op_type: Some(operation),
      }),
      ..Default::default()
    });
    request.set_timeout(self.timeout);
    self.session_started = true;
    let mut stream = self.service.execute_plan(request).await?.into_inner();
    let mut result = ExecutionResult::default();
    while let Some(response) = stream.message().await? {
      ensure!(
        response.session_id == self.session_id,
        "Sail 返回了其他会话的数据"
      );
      ensure!(
        response.operation_id == operation_id,
        "Sail 返回的操作 ID 不匹配"
      );
      if let Some(server_id) = &self.server_session_id {
        ensure!(
          server_id == &response.server_side_session_id,
          "Sail 会话已改变"
        );
      } else {
        self.server_session_id = Some(response.server_side_session_id);
      }
      match response.response_type {
        Some(ResponseType::ArrowBatch(batch)) => {
          ensure!(
            batch.num_chunks_in_batch.unwrap_or(1) == 1,
            "不支持分片 Arrow 批次"
          );
          let reader = StreamReader::try_new(Cursor::new(batch.data), None)
            .context("无法解码 Sail 返回的 Arrow IPC 数据")?;
          let mut row_count = 0;
          for record_batch in reader {
            let record_batch = record_batch?;
            row_count += record_batch.num_rows() as i64;
            result.batches.push(record_batch);
          }
          ensure!(row_count == batch.row_count, "Arrow 批次行数不匹配");
        }
        Some(ResponseType::SqlCommandResult(command)) => {
          ensure!(result.relation.is_none(), "Sail 返回了重复的 SQL relation");
          result.relation = command.relation;
        }
        None | Some(ResponseType::ResultComplete(_)) | Some(ResponseType::ExecutionProgress(_)) => {
        }
        Some(_) => bail!("Sail 返回了此示例不支持的响应类型"),
      }
    }
    Ok(result)
  }
}

fn sql_relation(query: &str) -> Relation {
  Relation {
    common: None,
    rel_type: Some(RelType::Sql(crate::proto::Sql {
      query: query.to_owned(),
      ..Default::default()
    })),
  }
}
