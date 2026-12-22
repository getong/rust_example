mod client;

#[allow(dead_code)]
mod proto {
  tonic::include_proto!("spark.connect");
}

pub use client::SailClient;
