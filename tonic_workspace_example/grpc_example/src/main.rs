use std::{env, error::Error, io, net::SocketAddr, time::Duration};

use grpc::{ClientStubExt, RequestOptions, SingleResponse};
use grpc_example::{
  todo::{CreateTodoRequest, GetTodosRequest},
  todo_grpc::TodoClient,
};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
  let endpoint = env::var("GRPC_ENDPOINT").unwrap_or_else(|_| "http://127.0.0.1:50051".to_owned());
  let address: SocketAddr = endpoint
    .strip_prefix("http://")
    .unwrap_or(&endpoint)
    .parse()?;
  let mut arguments = env::args().skip(1);
  let name = arguments
    .next()
    .unwrap_or_else(|| "学习 Rust gRPC".to_owned());
  let description = arguments
    .next()
    .unwrap_or_else(|| "使用 grpc crate 创建并查询 Todo".to_owned());
  let priority: i32 = arguments.next().map_or(Ok(1), |value| value.parse())?;

  let client = TodoClient::new_plain(
    &address.ip().to_string(),
    address.port(),
    grpc::ClientConf::new(),
  )?;

  let before =
    rpc_response(client.get_todos(RequestOptions::new(), GetTodosRequest::new())).await?;
  println!("创建前 Todo 数量: {}", before.get_todos().len());

  let mut request = CreateTodoRequest::new();
  request.set_name(name);
  request.set_description(description);
  request.set_priority(priority);
  let created = rpc_response(client.create_todo(RequestOptions::new(), request)).await?;
  if !created.get_status() {
    return Err(io::Error::new(io::ErrorKind::InvalidInput, created.get_error().to_owned()).into());
  }
  println!("创建成功: {}", created.get_status());

  let after = rpc_response(client.get_todos(RequestOptions::new(), GetTodosRequest::new())).await?;
  println!("创建后 Todo 数量: {}", after.get_todos().len());
  for todo in after.get_todos() {
    println!(
      "- {} | {} | 优先级: {} | 已完成: {}",
      todo.get_name(),
      todo.get_description(),
      todo.get_priority(),
      todo.get_completed()
    );
  }

  Ok(())
}

async fn rpc_response<Message: Send + 'static>(
  response: SingleResponse<Message>,
) -> Result<Message, Box<dyn Error>> {
  Ok(tokio::time::timeout(Duration::from_secs(5), response.drop_metadata()).await??)
}
