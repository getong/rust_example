use wide::f32x8;

#[derive(Clone)]
pub(crate) struct Particles {
  pub(crate) positions: Vec<f32>,
  pub(crate) velocities: Vec<f32>,
}

impl Particles {
  pub(crate) fn seeded(count: usize) -> Self {
    Self {
      positions: (0 .. count)
        .map(|index| (index % 1024) as f32 / 512.0 - 1.0)
        .collect(),
      velocities: (0 .. count)
        .map(|index| (index % 127) as f32 / 127.0 - 0.5)
        .collect(),
    }
  }
}

#[repr(C)]
#[derive(Clone, Copy)]
#[cfg_attr(feature = "gpu", derive(bytemuck::Pod, bytemuck::Zeroable))]
pub(crate) struct Settings {
  pub(crate) timestep: f32,
  pub(crate) stiffness: f32,
  pub(crate) damping: f32,
  pub(crate) steps: u32,
}

impl Settings {
  pub(crate) fn new(steps: u32) -> Self {
    Self {
      timestep: 0.016,
      stiffness: 0.8,
      damping: 0.999,
      steps,
    }
  }
}

pub(crate) fn simulate_scalar(particles: &mut Particles, settings: Settings) {
  for (position, velocity) in particles
    .positions
    .iter_mut()
    .zip(&mut particles.velocities)
  {
    simulate_one(position, velocity, settings);
  }
}

fn simulate_one(position: &mut f32, velocity: &mut f32, settings: Settings) {
  for _ in 0 .. settings.steps {
    let acceleration = -*position * settings.stiffness;
    *velocity = (*velocity + acceleration * settings.timestep) * settings.damping;
    *position += *velocity * settings.timestep;
  }
}

pub(crate) fn simulate_simd(particles: &mut Particles, settings: Settings) {
  let timestep = f32x8::splat(settings.timestep);
  let stiffness = f32x8::splat(settings.stiffness);
  let damping = f32x8::splat(settings.damping);
  let (position_chunks, position_tail) = particles.positions.as_chunks_mut::<8>();
  let (velocity_chunks, velocity_tail) = particles.velocities.as_chunks_mut::<8>();

  for (position_chunk, velocity_chunk) in position_chunks.iter_mut().zip(velocity_chunks) {
    let mut position = f32x8::from_array(*position_chunk);
    let mut velocity = f32x8::from_array(*velocity_chunk);
    for _ in 0 .. settings.steps {
      let acceleration = -position * stiffness;
      velocity = (velocity + acceleration * timestep) * damping;
      position += velocity * timestep;
    }
    *position_chunk = position.to_array();
    *velocity_chunk = velocity.to_array();
  }

  for (position, velocity) in position_tail.iter_mut().zip(velocity_tail) {
    simulate_one(position, velocity, settings);
  }
}
