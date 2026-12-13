use influxdb3::{DataPointBuilder, FieldDataType, InfluxDbClientBuilder};
use jiff::Timestamp;

#[tokio::main]
async fn main() {
  let influxdb_client = InfluxDbClientBuilder::new()
    .server_endpoint("http://localhost:8181")
    .token("apiv3_fVk554m9Nlx7uJ18t_n0n8xxgtbCP7Ud0RwaTmm5dPxWNf62HRuyvRo9cnL1uwrTDLeG22zxK7QdmZLFP-klPw")
    .database("weather")
    .build()
    .unwrap();

  let data_point = DataPointBuilder::new()
    .table("France")
    .tag("city", "Paris")
    .tag("district", "second")
    .tag("sensor_id", "XKCD722")
    .field("temperature", FieldDataType::Float(19.78))
    .field("hygrometry", FieldDataType::Float(51.0))
    .timestamp_nanos(
      "2025-12-29T21:10:59.126Z"
        .parse::<Timestamp>()
        .unwrap()
        .as_nanosecond()
        .try_into()
        .unwrap(),
    )
    .build()
    .unwrap();

  match influxdb_client.write_one(data_point).await {
    Ok(cluster_uuid_opt) => {
      println!("Writing successful : cluster_uuid = {:?}", cluster_uuid_opt);
    }
    Err(error_detail) => {
      println!("Failure : {:?}", error_detail);
    }
  }
}
