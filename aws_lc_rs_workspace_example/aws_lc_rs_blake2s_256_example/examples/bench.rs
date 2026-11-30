//! End-to-end timings, including allocation/copy overhead; no wire serialization.
use std::{
  hint::black_box,
  time::{Duration, Instant},
};

use aws_lc_rs_blake2s_256_example::RecipientSecretKey;

fn measure(mut operation: impl FnMut(), bytes: usize) -> (f64, f64) {
  for _ in 0 .. 20 {
    operation();
  }
  let start = Instant::now();
  let mut count = 0u64;
  while start.elapsed() < Duration::from_millis(500) {
    operation();
    count += 1;
  }
  let seconds = start.elapsed().as_secs_f64();
  (
    seconds * 1e6 / count as f64,
    bytes as f64 * count as f64 / seconds / 1048576.0,
  )
}
fn main() {
  let (us, _) = measure(
    || {
      black_box(RecipientSecretKey::generate().unwrap());
    },
    0,
  );
  println!("keygen: {us:.2} us/op");
  let (sk, pk) = RecipientSecretKey::generate().unwrap();
  println!("bytes\tseal us\tseal MiB/s\troundtrip us\troundtrip MiB/s");
  for size in [64, 1024, 16 * 1024, 1024 * 1024] {
    let data = vec![0x5a; size];
    let (seal_us, seal_rate) = measure(
      || {
        black_box(pk.seal(black_box(data.clone()), b"bench").unwrap());
      },
      size,
    );
    let (round_us, round_rate) = measure(
      || {
        let message = pk.seal(black_box(data.clone()), b"bench").unwrap();
        black_box(sk.open(message, b"bench").unwrap());
      },
      size,
    );
    println!("{size}\t{seal_us:.2}\t{seal_rate:.2}\t{round_us:.2}\t{round_rate:.2}");
  }
}
