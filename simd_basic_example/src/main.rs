#![feature(portable_simd)]

use std::{
  simd::{Select, Simd, cmp::SimdPartialOrd},
  thread,
  time::Instant,
};

const SIZE: usize = 16_384;
const MAX_ITERATIONS: u32 = 1_000;

type Floats = Simd<f32, 32>;
type Counts = Simd<u32, 32>;

// Counts the iterations before each of 32 points escapes, all at once.
fn escape_counts(cx: Floats, cy: Floats) -> Counts {
  let (mut x, mut y) = (Floats::splat(0.0), Floats::splat(0.0));
  let mut counts = Counts::splat(0);
  for _ in 0 .. MAX_ITERATIONS {
    let (x2, y2) = (x * x, y * y);
    // One boolean per lane: the points that have not escaped yet.
    let inside = (x2 + y2).simd_le(Floats::splat(4.0));
    if !inside.any() {
      break;
    }
    counts += inside.select(Counts::splat(1), Counts::splat(0));
    let xy = x * y;
    x = x2 - y2 + cx;
    y = xy + xy + cy;
  }
  counts
}

// Draws one row of the region [-2, 0.5] by [-1.25, 1.25], 32 pixels at a time.
fn draw_row(row: usize, pixels: &mut [u32]) {
  let scale = 2.5 / SIZE as f32;
  let cy = Floats::splat(-1.25 + row as f32 * scale);
  let lanes = Floats::from_array(std::array::from_fn(|lane| lane as f32));
  for (chunk, out) in pixels.chunks_exact_mut(32).enumerate() {
    let column = Floats::splat((chunk * 32) as f32) + lanes;
    let cx = Floats::splat(-2.0) + column * Floats::splat(scale);
    escape_counts(cx, cy).copy_to_slice(out);
  }
}

fn main() {
  let threads = thread::available_parallelism().map_or(1, |n| n.get());
  let mut image = vec![0u32; SIZE * SIZE];
  let start = Instant::now();

  // Deal the rows out like cards so that every thread gets a similar share of
  // the expensive rows near the set.
  let mut shares: Vec<Vec<_>> = (0 .. threads).map(|_| Vec::new()).collect();
  for (row, pixels) in image.chunks_mut(SIZE).enumerate() {
    shares[row % threads].push((row, pixels));
  }
  thread::scope(|scope| {
    for share in shares {
      scope.spawn(move || {
        for (row, pixels) in share {
          draw_row(row, pixels);
        }
      });
    }
  });

  let seconds = start.elapsed().as_secs_f64();
  let checksum: u64 = image.iter().map(|&count| u64::from(count)).sum();
  println!("{threads} threads: {seconds:.3} s, checksum {checksum}");
}

// copy from https://www.vectorware.com/blog/beating-cuda-with-ordinary-rust/
