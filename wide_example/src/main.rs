mod simulation;

#[cfg(feature = "gpu")]
mod gpu;

use std::{
  hint::black_box,
  time::{Duration, Instant},
};

use simulation::{Particles, Settings, simulate_scalar, simulate_simd};

type AppResult<T> = Result<T, Box<dyn std::error::Error>>;

const SAMPLES: usize = 5;

fn main() -> AppResult<()> {
  let mut arguments = std::env::args().skip(1);
  let first = arguments.next();
  if matches!(first.as_deref(), Some("--help" | "-h")) {
    println!("用法: cargo run --release [--features gpu] -- [粒子数] [模拟步数]");
    println!("默认: 262147 个粒子，256 步；gpu feature 启用 wgpu compute 对照。");
    return Ok(());
  }
  let count = first.as_deref().unwrap_or("262147").parse::<usize>()?;
  let steps = arguments
    .next()
    .as_deref()
    .unwrap_or("256")
    .parse::<u32>()?;
  if arguments.next().is_some() || count == 0 || steps == 0 {
    return Err("请提供正整数粒子数和步数；使用 --help 查看用法".into());
  }

  let input = Particles::seeded(count);
  let settings = Settings::new(steps);
  println!("粒子: {count}，步数: {steps}，计时: 预热后 {SAMPLES} 次的中位数");
  println!("wide 在 CPU 上执行 SIMD；f32x8 每批处理 8 个 f32。");

  let (scalar, scalar_time) = benchmark_cpu(&input, settings, simulate_scalar);
  let (simd, simd_time) = benchmark_cpu(&input, settings, simulate_simd);
  let simd_error = validate(&scalar, &simd)?;
  println!(
    "标量 Rust 循环: {:9.3} ms",
    scalar_time.as_secs_f64() * 1000.0
  );
  println!(
    "wide CPU SIMD: {:9.3} ms，相对标量 {}，最大绝对误差 {simd_error:.6e}",
    simd_time.as_secs_f64() * 1000.0,
    speedup(scalar_time, simd_time),
  );

  #[cfg(feature = "gpu")]
  {
    let setup_start = Instant::now();
    let gpu = pollster::block_on(gpu::GpuSimulation::new(count, settings))?;
    println!(
      "GPU 初始化: {:.3} ms",
      setup_start.elapsed().as_secs_f64() * 1000.0
    );
    black_box(gpu.run(&input)?);
    let mut times = Vec::with_capacity(SAMPLES);
    for _ in 0 .. SAMPLES {
      let start = Instant::now();
      let output = gpu.run(black_box(&input))?;
      times.push(start.elapsed());
      validate(&scalar, black_box(&output))?;
    }
    let gpu_time = median(times);
    println!(
      "wgpu GPU 计算: {:9.3} ms，相对标量 {}，相对 wide {}（含上传、等待和回读）",
      gpu_time.as_secs_f64() * 1000.0,
      speedup(scalar_time, gpu_time),
      speedup(simd_time, gpu_time),
    );
  }

  #[cfg(not(feature = "gpu"))]
  println!("GPU 对照: cargo run --release --features gpu -- {count} {steps}");

  println!("结果校验通过。Rust 编译器也可能自动向量化标量循环，加速比以实测为准。");
  Ok(())
}

fn benchmark_cpu(
  input: &Particles,
  settings: Settings,
  simulate: fn(&mut Particles, Settings),
) -> (Particles, Duration) {
  let mut output = input.clone();
  simulate(black_box(&mut output), black_box(settings));
  black_box(&output);

  let mut times = Vec::with_capacity(SAMPLES);
  for _ in 0 .. SAMPLES {
    output.positions.copy_from_slice(&input.positions);
    output.velocities.copy_from_slice(&input.velocities);
    let start = Instant::now();
    simulate(black_box(&mut output), black_box(settings));
    times.push(start.elapsed());
    black_box(&output);
  }
  (output, median(times))
}

fn median(mut times: Vec<Duration>) -> Duration {
  times.sort_unstable();
  times[times.len() / 2]
}

fn speedup(baseline: Duration, elapsed: Duration) -> String {
  if baseline.is_zero() || elapsed.is_zero() {
    "N/A（耗时低于计时精度）".to_owned()
  } else {
    format!("{:.2}x", baseline.as_secs_f64() / elapsed.as_secs_f64())
  }
}

fn validate(expected: &Particles, actual: &Particles) -> AppResult<f32> {
  let mut max_error = 0.0_f32;
  for (field, reference, result) in [
    ("position", &expected.positions, &actual.positions),
    ("velocity", &expected.velocities, &actual.velocities),
  ] {
    if reference.len() != result.len() {
      return Err(format!("{field} 输出长度不一致").into());
    }
    for (index, (&expected_value, &actual_value)) in reference.iter().zip(result).enumerate() {
      let error = (expected_value - actual_value).abs();
      let tolerance = 1.0e-4 + 1.0e-4 * expected_value.abs();
      if !expected_value.is_finite() || !actual_value.is_finite() || error > tolerance {
        return Err(
          format!("{field}[{index}] 校验失败: expected={expected_value}, actual={actual_value}")
            .into(),
        );
      }
      max_error = max_error.max(error);
    }
  }
  Ok(max_error)
}
