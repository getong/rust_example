use influxdb3_client::{Client, Point, QueryResult};

#[tokio::main]
async fn main() -> influxdb3_client::Result<()> {
  let client = Client::from_env().await?;

  let points = vec![
    Point::new("rust_weather")
      .tag("city", "Paris")
      .tag("sensor_id", "sensor-01")
      .field("temperature", 20.5_f64)
      .field("humidity", 48_i64)
      .field("online", true),
    Point::new("rust_weather")
      .tag("city", "Shanghai")
      .tag("sensor_id", "sensor-02")
      .field("temperature", 25.3_f64)
      .field("humidity", 65_i64)
      .field("online", true),
  ];
  client.write(points).await?;
  println!("Wrote 2 weather points.");

  client
    .write("rust_cpu,host=server-01 usage_user=42.3,usage_system=1.2")
    .await?;
  println!("Wrote 1 CPU point using line protocol.");

  let weather = client
    .sql(
      "SELECT time, city, sensor_id, temperature, humidity, online FROM rust_weather ORDER BY \
       time DESC LIMIT 10",
    )
    .await?;
  print_result("Latest weather readings", weather)?;

  let city_weather = client
    .sql(
      "SELECT time, city, temperature, humidity FROM rust_weather WHERE city = $city ORDER BY \
       time DESC LIMIT 5",
    )
    .param("city", "Paris")
    .await?;
  print_result(
    "Weather readings for Paris (parameterized SQL)",
    city_weather,
  )?;

  let cpu_count = client
    .sql("SELECT COUNT(*) AS total FROM rust_cpu WHERE host = $host")
    .param("host", "server-01")
    .await?;
  print_result("CPU point count for server-01", cpu_count)?;

  let average_temperature = client
    .influxql("SELECT MEAN(temperature) AS mean_temperature FROM rust_weather GROUP BY city")
    .await?;
  print_result("Mean temperature by city (InfluxQL)", average_temperature)?;

  Ok(())
}

fn print_result(title: &str, result: QueryResult) -> influxdb3_client::Result<()> {
  println!("\n{title} ({} rows)", result.num_rows());
  println!("{}", result.column_names().join("\t"));

  for row in result {
    let row = row?;
    let values = row
      .values()
      .iter()
      .map(ToString::to_string)
      .collect::<Vec<_>>();
    println!("{}", values.join("\t"));
  }

  Ok(())
}
