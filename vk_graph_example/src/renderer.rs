use std::sync::Arc;

use anyhow::{Context, Result};
use bytemuck::{Pod, Zeroable, bytes_of, cast_slice};
use glam::{Mat4, Vec3};
use vk_graph::{
  Graph,
  cmd::{LoadOp, StoreOp},
  driver::{
    ash::vk,
    buffer::{Buffer, BufferInfo},
    compute::{ComputePipeline, ComputePipelineInfo},
    device::Device,
    graphics::{BlendInfo, DepthStencilInfo, GraphicsPipeline, GraphicsPipelineInfo},
    image::{Image, ImageInfo},
    shader::{SamplerInfo, Shader},
    sync::AccessType,
  },
  node::AnyImageNode,
  pool::{Pool, lazy::LazyPool},
};

use crate::{Scene, Settings};

pub const PARTICLE_COUNT: u32 = 65_536;
const SIMULATION_SIZE: [u32; 2] = [768, 512];

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct FrameUniform {
  viewport: [f32; 4],
  camera: [f32; 4],
  effects: [f32; 4],
  controls: [f32; 4],
  view_projection: [[f32; 4]; 4],
}

pub struct RenderOutput {
  pub hdr: AnyImageNode,
  pub bloom: AnyImageNode,
  pub passes: Vec<&'static str>,
  pub resolution: [u32; 2],
  pub command_count: usize,
}

pub struct Renderer {
  cache: LazyPool,
  scene: ComputePipeline,
  reaction: ComputePipeline,
  particles: ComputePipeline,
  bloom: ComputePipeline,
  mesh: GraphicsPipeline,
  particle_draw: GraphicsPipeline,
  composite: GraphicsPipeline,
  vertices: Arc<Buffer>,
  indices: Arc<Buffer>,
  index_count: u32,
  particle_buffer: Arc<Buffer>,
  chemicals: [Arc<Image>; 2],
  chemical_index: usize,
  initialized: bool,
  cleared: bool,
}

macro_rules! spirv {
  ($name:literal) => {
    include_bytes!(concat!(env!("OUT_DIR"), "/", $name, ".spv")).as_slice()
  };
}

impl Renderer {
  pub fn new(device: &Device) -> Result<Self> {
    let clamp_sampler = SamplerInfo::builder()
      .address_mode_u(vk::SamplerAddressMode::CLAMP_TO_EDGE)
      .address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE);
    let scene = ComputePipeline::create(
      device,
      ComputePipelineInfo::default(),
      Shader::new_compute(spirv!("scene.comp")),
    )
    .context("create scene compute pipeline")?;
    let reaction = ComputePipeline::create(
      device,
      ComputePipelineInfo::default(),
      Shader::new_compute(spirv!("reaction.comp")),
    )
    .context("create reaction-diffusion pipeline")?;
    let particles = ComputePipeline::create(
      device,
      ComputePipelineInfo::default(),
      Shader::new_compute(spirv!("particles.comp")),
    )
    .context("create GPU particle pipeline")?;
    let bloom = ComputePipeline::create(
      device,
      ComputePipelineInfo::default(),
      Shader::new_compute(spirv!("bloom.comp")).image_sampler(0, clamp_sampler),
    )
    .context("create bloom pipeline")?;
    let mesh = GraphicsPipeline::create(
      device,
      GraphicsPipelineInfo::builder().cull_mode(vk::CullModeFlags::NONE),
      [
        Shader::new_vertex(spirv!("mesh.vert")),
        Shader::new_fragment(spirv!("mesh.frag")),
      ],
    )
    .context("create indexed PBR graphics pipeline")?;
    let particle_draw = GraphicsPipeline::create(
      device,
      GraphicsPipelineInfo::builder()
        .blend(BlendInfo::ADDITIVE)
        .cull_mode(vk::CullModeFlags::NONE),
      [
        Shader::new_vertex(spirv!("particles.vert")),
        Shader::new_fragment(spirv!("particles.frag")),
      ],
    )
    .context("create particle billboard graphics pipeline")?;
    let composite = GraphicsPipeline::create(
      device,
      GraphicsPipelineInfo::builder().cull_mode(vk::CullModeFlags::NONE),
      [
        Shader::new_vertex(spirv!("fullscreen.vert")),
        Shader::new_fragment(spirv!("composite.frag"))
          .image_sampler(1, clamp_sampler)
          .image_sampler(2, clamp_sampler),
      ],
    )
    .context("create HDR composite graphics pipeline")?;
    let (vertices, indices) = sphere_mesh(32, 48);
    let index_count = indices.len() as u32;
    let vertices = Arc::new(Buffer::create_from_slice(
      device,
      vk::BufferUsageFlags::VERTEX_BUFFER,
      cast_slice(&vertices),
    )?);
    let indices = Arc::new(Buffer::create_from_slice(
      device,
      vk::BufferUsageFlags::INDEX_BUFFER,
      cast_slice(&indices),
    )?);
    let particle_buffer = Arc::new(Buffer::create(
      device,
      BufferInfo::device_mem(
        u64::from(PARTICLE_COUNT) * 32,
        vk::BufferUsageFlags::STORAGE_BUFFER,
      ),
    )?);
    let chemical_info = ImageInfo::image_2d(
      SIMULATION_SIZE[0],
      SIMULATION_SIZE[1],
      vk::Format::R32G32_SFLOAT,
      vk::ImageUsageFlags::STORAGE
        | vk::ImageUsageFlags::SAMPLED
        | vk::ImageUsageFlags::TRANSFER_DST,
    );
    let chemicals = [
      Arc::new(Image::create(device, chemical_info)?),
      Arc::new(Image::create(device, chemical_info)?),
    ];
    Ok(Self {
      cache: LazyPool::new(device),
      scene,
      reaction,
      particles,
      bloom,
      mesh,
      particle_draw,
      composite,
      vertices,
      indices,
      index_count,
      particle_buffer,
      chemicals,
      chemical_index: 0,
      initialized: false,
      cleared: false,
    })
  }

  pub fn reset_simulation(&mut self) {
    self.initialized = false;
    self.cleared = false;
  }

  pub fn render(
    &mut self,
    graph: &mut Graph,
    target: impl Into<AnyImageNode>,
    size: [u32; 2],
    settings: &Settings,
    time: f32,
    delta: f32,
  ) -> Result<RenderOutput> {
    let target = target.into();
    let width = ((size[0] as f32 * settings.render_scale) as u32).max(1);
    let height = ((size[1] as f32 * settings.render_scale) as u32).max(1);
    let yaw = settings.yaw + if settings.orbit { time * 0.12 } else { 0.0 };
    let pitch = (settings.pitch
      + if settings.scene == Scene::Particles {
        0.55
      } else {
        0.0
      })
    .clamp(-1.3, 1.3);
    let camera = Vec3::new(
      pitch.cos() * yaw.sin(),
      pitch.sin(),
      pitch.cos() * yaw.cos(),
    ) * settings.distance;
    let view = Mat4::look_at_rh(camera, Vec3::ZERO, Vec3::Y);
    let mut projection = Mat4::perspective_rh(
      60_f32.to_radians(),
      size[0] as f32 / size[1] as f32,
      0.05,
      100.0,
    );
    projection.y_axis.y *= -1.0;
    let uniform = FrameUniform {
      viewport: [width as f32, height as f32, time, delta],
      camera: [yaw, pitch, settings.distance, settings.scene as u8 as f32],
      effects: [settings.exposure, settings.bloom, settings.aberration, 0.0],
      controls: [
        settings.speed,
        settings.feed,
        settings.particle_brightness,
        f32::from(settings.high_quality),
      ],
      view_projection: (projection * view).to_cols_array_2d(),
    };
    let mut uniform_buffer = self.cache.resource(BufferInfo::host_mem(
      size_of::<FrameUniform>() as u64,
      vk::BufferUsageFlags::UNIFORM_BUFFER,
    ))?;
    uniform_buffer.copy_from_slice(0, bytes_of(&uniform));
    let uniform_node = graph.bind_resource(uniform_buffer);
    let mut passes = Vec::with_capacity(16);
    let mut extra_commands = 0;
    let mut chemical_nodes = [
      graph.bind_resource(&self.chemicals[0]),
      graph.bind_resource(&self.chemicals[1]),
    ];
    if !self.cleared {
      for node in chemical_nodes {
        graph.clear_color_image(node, [1.0, 0.0, 0.0, 0.0]);
      }
      self.cleared = true;
      extra_commands += 2;
    }
    if settings.scene == Scene::Reaction {
      let substeps = if self.initialized && settings.paused {
        0
      } else {
        settings.simulation_steps
      };
      for _ in 0 .. substeps {
        let source = chemical_nodes[self.chemical_index];
        let destination = chemical_nodes[1 - self.chemical_index];
        let initialize = u32::from(!self.initialized);
        graph
          .begin_cmd()
          .debug_name("Gray-Scott / feedback step")
          .bind_pipeline(&self.reaction)
          .shader_resource_access(0, uniform_node, AccessType::ComputeShaderReadUniformBuffer)
          .shader_resource_access(
            1,
            source,
            AccessType::ComputeShaderReadSampledImageOrUniformTexelBuffer,
          )
          .shader_resource_access(2, destination, AccessType::ComputeShaderWrite)
          .record_cmd(move |cmd| {
            cmd.push_constants(0, bytes_of(&initialize)).dispatch(
              SIMULATION_SIZE[0].div_ceil(8),
              SIMULATION_SIZE[1].div_ceil(8),
              1,
            );
          });
        self.chemical_index = 1 - self.chemical_index;
        self.initialized = true;
      }
      if substeps > 0 {
        passes.push("Gray-Scott feedback / ping-pong");
        extra_commands += substeps as usize - 1;
      }
    }
    chemical_nodes.swap(0, self.chemical_index);
    let hdr = self.lease_image(
      graph,
      width,
      height,
      vk::Format::R16G16B16A16_SFLOAT,
      vk::ImageUsageFlags::STORAGE
        | vk::ImageUsageFlags::SAMPLED
        | vk::ImageUsageFlags::COLOR_ATTACHMENT,
    )?;
    graph
      .begin_cmd()
      .debug_name(settings.scene.pass_name())
      .bind_pipeline(&self.scene)
      .shader_resource_access(0, uniform_node, AccessType::ComputeShaderReadUniformBuffer)
      .shader_resource_access(1, hdr, AccessType::ComputeShaderWrite)
      .shader_resource_access(
        2,
        chemical_nodes[0],
        AccessType::ComputeShaderReadSampledImageOrUniformTexelBuffer,
      )
      .record_cmd(move |cmd| {
        cmd.dispatch(width.div_ceil(8), height.div_ceil(8), 1);
      });
    passes.push(settings.scene.pass_name());
    if settings.scene == Scene::Materials {
      let depth = self.lease_image(
        graph,
        width,
        height,
        vk::Format::D32_SFLOAT,
        vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT,
      )?;
      let vertices = graph.bind_resource(&self.vertices);
      let indices = graph.bind_resource(&self.indices);
      let count = self.index_count;
      graph
        .begin_cmd()
        .debug_name("49 indexed PBR instances / depth test")
        .bind_pipeline(&self.mesh)
        .shader_resource_access(0, uniform_node, AccessType::AnyShaderReadUniformBuffer)
        .resource_access(vertices, AccessType::VertexBuffer)
        .resource_access(indices, AccessType::IndexBuffer)
        .color_attachment_image(0, hdr, LoadOp::Load, StoreOp::Store)
        .depth_stencil(DepthStencilInfo::DEPTH_WRITE_LESS)
        .depth_stencil_attachment_image(
          depth,
          LoadOp::Clear(vk::ClearDepthStencilValue {
            depth: 1.0,
            stencil: 0,
          }),
          StoreOp::DontCare,
        )
        .record_cmd(move |cmd| {
          cmd
            .bind_vertex_buffer(0, vertices, 0)
            .bind_index_buffer(indices, 0, vk::IndexType::UINT32)
            .draw_indexed(count, 49, 0, 0, 0);
        });
      passes.push("Indexed instancing + GGX + depth");
    }
    if settings.scene == Scene::Particles {
      let particles = graph.bind_resource(&self.particle_buffer);
      graph
        .begin_cmd()
        .debug_name("65,536 particle positions / compute SSBO")
        .bind_pipeline(&self.particles)
        .shader_resource_access(0, uniform_node, AccessType::ComputeShaderReadUniformBuffer)
        .shader_resource_access(1, particles, AccessType::ComputeShaderWrite)
        .record_cmd(|cmd| {
          cmd.dispatch(PARTICLE_COUNT.div_ceil(256), 1, 1);
        });
      graph
        .begin_cmd()
        .debug_name("Instanced billboards / additive blending")
        .bind_pipeline(&self.particle_draw)
        .shader_resource_access(0, uniform_node, AccessType::VertexShaderReadUniformBuffer)
        .shader_resource_access(1, particles, AccessType::VertexShaderReadOther)
        .color_attachment_image(0, hdr, LoadOp::Load, StoreOp::Store)
        .record_cmd(|cmd| {
          cmd.draw(6, PARTICLE_COUNT, 0, 0);
        });
      passes.extend([
        "Compute particles / storage buffer",
        "Instanced additive billboards",
      ]);
    }
    let bloom_width = (width / 2).max(1);
    let bloom_height = (height / 2).max(1);
    let bloom_a = self.lease_image(
      graph,
      bloom_width,
      bloom_height,
      vk::Format::R16G16B16A16_SFLOAT,
      vk::ImageUsageFlags::STORAGE | vk::ImageUsageFlags::SAMPLED,
    )?;
    let bloom_b = self.lease_image(
      graph,
      bloom_width,
      bloom_height,
      vk::Format::R16G16B16A16_SFLOAT,
      vk::ImageUsageFlags::STORAGE | vk::ImageUsageFlags::SAMPLED,
    )?;
    for (source, destination, parameters, name) in [
      (
        hdr,
        bloom_a,
        [1.0_f32, 0.0, 1.0, 0.0],
        "Bloom / bright extract + horizontal",
      ),
      (
        bloom_a,
        bloom_b,
        [0.0, 1.0, 0.0, 0.0],
        "Bloom / vertical Gaussian",
      ),
      (
        bloom_b,
        bloom_a,
        [2.0, 0.0, 0.0, 0.0],
        "Bloom / wide horizontal",
      ),
      (
        bloom_a,
        bloom_b,
        [0.0, 2.0, 0.0, 0.0],
        "Bloom / wide vertical",
      ),
    ] {
      graph
        .begin_cmd()
        .debug_name(name)
        .bind_pipeline(&self.bloom)
        .shader_resource_access(
          0,
          source,
          AccessType::ComputeShaderReadSampledImageOrUniformTexelBuffer,
        )
        .shader_resource_access(1, destination, AccessType::ComputeShaderWrite)
        .record_cmd(move |cmd| {
          cmd.push_constants(0, cast_slice(&parameters)).dispatch(
            bloom_width.div_ceil(8),
            bloom_height.div_ceil(8),
            1,
          );
        });
      passes.push(name);
    }
    graph
      .begin_cmd()
      .debug_name("Composite / ACES + chromatic aberration + dither")
      .bind_pipeline(&self.composite)
      .shader_resource_access(0, uniform_node, AccessType::FragmentShaderReadUniformBuffer)
      .shader_resource_access(
        1,
        hdr,
        AccessType::FragmentShaderReadSampledImageOrUniformTexelBuffer,
      )
      .shader_resource_access(
        2,
        bloom_b,
        AccessType::FragmentShaderReadSampledImageOrUniformTexelBuffer,
      )
      .color_attachment_image(0, target, LoadOp::DontCare, StoreOp::Store)
      .record_cmd(|cmd| {
        cmd.draw(3, 1, 0, 0);
      });
    passes.push("Composite / ACES + aberration + dither");
    let command_count = passes.len() + extra_commands;
    Ok(RenderOutput {
      hdr,
      bloom: bloom_b,
      passes,
      resolution: [width, height],
      command_count,
    })
  }

  fn lease_image(
    &mut self,
    graph: &mut Graph,
    width: u32,
    height: u32,
    format: vk::Format,
    usage: vk::ImageUsageFlags,
  ) -> Result<AnyImageNode> {
    Ok(
      graph
        .bind_resource(
          self
            .cache
            .resource(ImageInfo::image_2d(width, height, format, usage))?,
        )
        .into(),
    )
  }
}

fn sphere_mesh(latitude_count: u32, longitude_count: u32) -> (Vec<[f32; 6]>, Vec<u32>) {
  let mut vertices = Vec::with_capacity(((latitude_count + 1) * (longitude_count + 1)) as usize);
  let mut indices = Vec::with_capacity((latitude_count * longitude_count * 6) as usize);
  for latitude in 0 ..= latitude_count {
    let theta = latitude as f32 / latitude_count as f32 * std::f32::consts::PI;
    for longitude in 0 ..= longitude_count {
      let phi = longitude as f32 / longitude_count as f32 * std::f32::consts::TAU;
      let position = [
        theta.sin() * phi.cos(),
        theta.cos(),
        theta.sin() * phi.sin(),
      ];
      vertices.push([
        position[0],
        position[1],
        position[2],
        position[0],
        position[1],
        position[2],
      ]);
    }
  }
  for latitude in 0 .. latitude_count {
    for longitude in 0 .. longitude_count {
      let first = latitude * (longitude_count + 1) + longitude;
      let next = first + longitude_count + 1;
      indices.extend([first, next, first + 1, first + 1, next, next + 1]);
    }
  }
  (vertices, indices)
}
