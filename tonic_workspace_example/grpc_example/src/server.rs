use std::{env, error::Error, net::SocketAddr};

use grpc_example::{TodoService, todo_grpc::TodoServer};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
  let address: SocketAddr = env::var("GRPC_ADDR")
    .unwrap_or_else(|_| "127.0.0.1:50051".to_owned())
    .parse()?;

  let mut builder = grpc::ServerBuilder::new_plain();
  builder.http.set_addr(address)?;
  builder.add_service(TodoServer::new_service_def(TodoService::default()));
  let server = builder.build()?;

  println!("Todo gRPC server listening on {}", server.local_addr());
  tokio::signal::ctrl_c().await?;
  drop(server);

  Ok(())
}
