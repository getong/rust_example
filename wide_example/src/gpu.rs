use std::{sync::mpsc, time::Duration};

use wgpu::util::DeviceExt;

use crate::{
  AppResult,
  simulation::{Particles, Settings},
};

pub(crate) struct GpuSimulation {
  device: wgpu::Device,
  queue: wgpu::Queue,
  pipeline: wgpu::ComputePipeline,
  bind_group: wgpu::BindGroup,
  positions: wgpu::Buffer,
  velocities: wgpu::Buffer,
  readback: wgpu::Buffer,
  bytes_per_field: u64,
  workgroups: u32,
}

impl GpuSimulation {
  pub(crate) async fn new(count: usize, settings: Settings) -> AppResult<Self> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = instance
      .request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        ..Default::default()
      })
      .await?;
    let info = adapter.get_info();
    println!(
      "GPU 适配器: {} ({:?}, {:?})",
      info.name, info.backend, info.device_type
    );
    if info.device_type == wgpu::DeviceType::Cpu {
      println!("当前适配器是软件实现，计时不代表硬件 GPU 性能。");
    }
    let (device, queue) = adapter
      .request_device(&wgpu::DeviceDescriptor {
        label: Some("particle simulation"),
        ..Default::default()
      })
      .await?;

    let bytes_per_field = u64::try_from(count)?
      .checked_mul(size_of::<f32>() as u64)
      .ok_or("粒子缓冲区大小溢出")?;
    let workgroups = u32::try_from(count.div_ceil(256))?;
    let limits = device.limits();
    if bytes_per_field > limits.max_storage_buffer_binding_size
      || bytes_per_field > limits.max_buffer_size / 2
      || workgroups > limits.max_compute_workgroups_per_dimension
    {
      return Err("粒子数量超出 GPU 示例的缓冲区或工作组限制，请减小粒子数".into());
    }

    let storage_buffer = |label| {
      device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: bytes_per_field,
        usage: wgpu::BufferUsages::STORAGE
          | wgpu::BufferUsages::COPY_DST
          | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
      })
    };
    let positions = storage_buffer("positions");
    let velocities = storage_buffer("velocities");
    let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
      label: Some("simulation settings"),
      contents: bytemuck::bytes_of(&settings),
      usage: wgpu::BufferUsages::UNIFORM,
    });
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
      label: Some("CPU readback"),
      size: bytes_per_field * 2,
      usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
      mapped_at_creation: false,
    });
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
      label: Some("particle compute shader"),
      source: wgpu::ShaderSource::Wgsl(include_str!("particles.wgsl").into()),
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
      label: Some("particle compute pipeline"),
      layout: None,
      module: &shader,
      entry_point: Some("main"),
      compilation_options: Default::default(),
      cache: None,
    });
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
      label: Some("particle buffers"),
      layout: &pipeline.get_bind_group_layout(0),
      entries: &[
        wgpu::BindGroupEntry {
          binding: 0,
          resource: positions.as_entire_binding(),
        },
        wgpu::BindGroupEntry {
          binding: 1,
          resource: velocities.as_entire_binding(),
        },
        wgpu::BindGroupEntry {
          binding: 2,
          resource: uniform.as_entire_binding(),
        },
      ],
    });

    Ok(Self {
      device,
      queue,
      pipeline,
      bind_group,
      positions,
      velocities,
      readback,
      bytes_per_field,
      workgroups,
    })
  }

  pub(crate) fn run(&self, input: &Particles) -> AppResult<Particles> {
    self
      .queue
      .write_buffer(&self.positions, 0, bytemuck::cast_slice(&input.positions));
    self
      .queue
      .write_buffer(&self.velocities, 0, bytemuck::cast_slice(&input.velocities));
    let mut encoder = self
      .device
      .create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("particle commands"),
      });
    {
      let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
        label: Some("particle simulation"),
        timestamp_writes: None,
      });
      pass.set_pipeline(&self.pipeline);
      pass.set_bind_group(0, &self.bind_group, &[]);
      pass.dispatch_workgroups(self.workgroups, 1, 1);
    }
    encoder.copy_buffer_to_buffer(&self.positions, 0, &self.readback, 0, self.bytes_per_field);
    encoder.copy_buffer_to_buffer(
      &self.velocities,
      0,
      &self.readback,
      self.bytes_per_field,
      self.bytes_per_field,
    );
    let submission = self.queue.submit([encoder.finish()]);

    let slice = self.readback.slice(..);
    let (sender, receiver) = mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |result| {
      let _ = sender.send(result);
    });
    self.device.poll(wgpu::PollType::Wait {
      submission_index: submission,
      timeout: Some(Duration::from_secs(60)),
    })?;
    receiver.recv_timeout(Duration::from_secs(60))??;

    let mapped = slice.get_mapped_range()?;
    let values: &[f32] = bytemuck::cast_slice(&mapped);
    let (positions, velocities) = values.split_at(input.positions.len());
    let output = Particles {
      positions: positions.to_vec(),
      velocities: velocities.to_vec(),
    };
    drop(mapped);
    self.readback.unmap();
    Ok(output)
  }
}
