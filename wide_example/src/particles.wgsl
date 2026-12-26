struct Settings {
    timestep: f32,
    stiffness: f32,
    damping: f32,
    steps: u32,
}

@group(0) @binding(0) var<storage, read_write> positions: array<f32>;
@group(0) @binding(1) var<storage, read_write> velocities: array<f32>;
@group(0) @binding(2) var<uniform> settings: Settings;

@compute @workgroup_size(256)
fn main(@builtin(global_invocation_id) invocation: vec3<u32>) {
    let index = invocation.x;
    if index >= arrayLength(&positions) {
        return;
    }

    var position = positions[index];
    var velocity = velocities[index];
    for (var step = 0u; step < settings.steps; step += 1u) {
        let acceleration = -position * settings.stiffness;
        velocity = (velocity + acceleration * settings.timestep) * settings.damping;
        position += velocity * settings.timestep;
    }
    positions[index] = position;
    velocities[index] = velocity;
}
