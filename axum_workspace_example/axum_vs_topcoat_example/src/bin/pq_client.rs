use std::{
  env,
  io::{Read, Write},
  net::TcpStream,
  path::Path,
  sync::Arc,
  time::Duration,
};

use anyhow::{Context, Result, ensure};
use axum_vs_topcoat_example::tls::{DEFAULT_GROUP, client_config};
use rustls::{ClientConnection, StreamOwned, pki_types::ServerName};

fn main() -> Result<()> {
  let mut arguments = env::args().skip(1);
  let address = arguments
    .next()
    .context("用法: pq_client <HOST:PORT> <CA_PEM> [SERVER_NAME，默认 localhost]")?;
  let ca_path = arguments.next().context("缺少 CA_PEM 参数")?;
  let server_name = arguments.next().unwrap_or_else(|| "localhost".into());
  ensure!(arguments.next().is_none(), "参数过多");
  let group = env::var("TLS_GROUP").unwrap_or_else(|_| DEFAULT_GROUP.into());
  let config = client_config(Path::new(&ca_path), &group)?;
  let mut socket = TcpStream::connect(&address).context("无法连接 HTTPS 服务")?;
  socket.set_read_timeout(Some(Duration::from_secs(10)))?;
  socket.set_write_timeout(Some(Duration::from_secs(10)))?;
  let mut connection = ClientConnection::new(Arc::new(config), ServerName::try_from(server_name)?)?;
  connection
    .complete_io(&mut socket)
    .context("TLS 握手失败（检查密钥交换组、CA 及服务端名称）")?;
  let negotiated_group = connection
    .negotiated_key_exchange_group()
    .context("TLS 未协商密钥交换组")?;
  println!(
    "协商结果: {:?} / {:?} / {:?}",
    connection.protocol_version(),
    negotiated_group.name(),
    connection
      .negotiated_cipher_suite()
      .map(|suite| suite.suite()),
  );

  let mut stream = StreamOwned::new(connection, socket);
  write!(
    stream,
    "GET / HTTP/1.0\r\nHost: {address}\r\nConnection: close\r\n\r\n"
  )?;
  stream.flush()?;
  let mut response = String::new();
  stream.read_to_string(&mut response)?;
  ensure!(
    response.starts_with("HTTP/1.0 200 ") || response.starts_with("HTTP/1.1 200 "),
    "HTTPS 请求未返回 200: {response}"
  );
  println!("{response}");
  Ok(())
}
