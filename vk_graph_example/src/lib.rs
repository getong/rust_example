mod renderer;
mod ui;

use std::{path::PathBuf, time::Instant};

use anyhow::{Context, Result, ensure};
use clap::{Parser, ValueEnum};
use renderer::Renderer;
use vk_graph::{
  Graph,
  driver::{
    ash::vk,
    buffer::{Buffer, BufferInfo},
    device::{Device, DeviceInfo},
    image::{Image, ImageInfo},
    sync::AccessType,
  },
  pool::hash::HashPool,
};
use vk_graph_egui::Egui;
use vk_graph_window::{
  Window,
  winit::{
    dpi::LogicalSize,
    event::{ElementState, Event, MouseButton, MouseScrollDelta, WindowEvent},
    keyboard::{KeyCode, PhysicalKey},
  },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
#[repr(u8)]
pub enum Scene {
  Materials,
  Nebula,
  Aurora,
  Ocean,
  Tunnel,
  Fractal,
  Particles,
  Reaction,
}

impl Scene {
  pub const ALL: [Self; 8] = [
    Self::Materials,
    Self::Nebula,
    Self::Aurora,
    Self::Ocean,
    Self::Tunnel,
    Self::Fractal,
    Self::Particles,
    Self::Reaction,
  ];

  pub fn slug(self) -> &'static str {
    match self {
      Self::Materials => "materials",
      Self::Nebula => "nebula",
      Self::Aurora => "aurora",
      Self::Ocean => "ocean",
      Self::Tunnel => "tunnel",
      Self::Fractal => "fractal",
      Self::Particles => "particles",
      Self::Reaction => "reaction",
    }
  }

  pub fn title(self) -> &'static str {
    match self {
      Self::Materials => "CHROMATIC ATLAS",
      Self::Nebula => "STELLAR NURSERY",
      Self::Aurora => "POLAR FREQUENCIES",
      Self::Ocean => "AFTER THE SUN",
      Self::Tunnel => "INFINITE TRANSIT",
      Self::Fractal => "EIGHTH DIMENSION",
      Self::Particles => "ORBITAL BLOOM",
      Self::Reaction => "LIVING EQUATIONS",
    }
  }

  pub fn subtitle(self) -> &'static str {
    match self {
      Self::Materials => "49 materials. Three lights. One draw call.",
      Self::Nebula => "A procedural voyage through luminous interstellar dust.",
      Self::Aurora => "Layered curtains of light over a quiet polar horizon.",
      Self::Ocean => "Golden reflections meet a bioluminescent sea.",
      Self::Tunnel => "A chromatic journey with no final frame.",
      Self::Fractal => "Explore the surface of a power-eight Mandelbulb.",
      Self::Particles => "65,536 points of light, choreographed entirely on the GPU.",
      Self::Reaction => "Two chemicals. A feedback loop. Emergent patterns.",
    }
  }

  pub fn feature(self) -> &'static str {
    match self {
      Self::Materials => "INDEXED INSTANCING / PBR / DEPTH",
      Self::Nebula => "COMPUTE / FBM / VOLUMETRIC LAYERS",
      Self::Aurora => "STORAGE IMAGE / PROCEDURAL LIGHT",
      Self::Ocean => "HEIGHT FIELD / FRESNEL / REFLECTION",
      Self::Tunnel => "POLAR MAPPING / HDR EMISSION",
      Self::Fractal => "RAY MARCHING / DISTANCE ESTIMATION",
      Self::Particles => "COMPUTE SSBO / INSTANCING / ADDITIVE",
      Self::Reaction => "PERSISTENT IMAGES / PING-PONG / BARRIERS",
    }
  }

  fn pass_name(self) -> &'static str {
    match self {
      Self::Materials => "Compute / luminous stage",
      Self::Nebula => "Compute / volumetric nebula",
      Self::Aurora => "Compute / aurora curtains",
      Self::Ocean => "Compute / ocean height field",
      Self::Tunnel => "Compute / polar tunnel",
      Self::Fractal => "Compute / Mandelbulb ray march",
      Self::Particles => "Compute / galaxy background",
      Self::Reaction => "Compute / chemical color mapping",
    }
  }
}

pub struct Settings {
  scene: Scene,
  paused: bool,
  orbit: bool,
  show_ui: bool,
  show_graph: bool,
  exposure: f32,
  bloom: f32,
  aberration: f32,
  render_scale: f32,
  speed: f32,
  yaw: f32,
  pitch: f32,
  distance: f32,
  feed: f32,
  particle_brightness: f32,
  simulation_steps: u32,
  high_quality: bool,
}

impl Default for Settings {
  fn default() -> Self {
    Self {
      scene: Scene::Materials,
      paused: false,
      orbit: false,
      show_ui: true,
      show_graph: false,
      exposure: 1.3,
      bloom: 0.85,
      aberration: 0.35,
      render_scale: 0.75,
      speed: 1.0,
      yaw: 0.12,
      pitch: 0.18,
      distance: 7.3,
      feed: 0.5,
      particle_brightness: 0.75,
      simulation_steps: 16,
      high_quality: true,
    }
  }
}

#[derive(Parser)]
#[command(
  version,
  about = "VK / SPECTRA — eight interactive vk-graph GPU examples"
)]
struct Args {
  #[arg(long, value_enum)]
  scene: Option<Scene>,
  #[arg(long, default_value_t = 1440, value_parser = clap::value_parser!(u32).range(64..=7680))]
  width: u32,
  #[arg(long, default_value_t = 960, value_parser = clap::value_parser!(u32).range(64..=4320))]
  height: u32,
  #[arg(long, help = "Render to PNG without opening a window")]
  headless: bool,
  #[arg(
    long,
    help = "Render every scene to the output directory (implies headless)"
  )]
  capture_all: bool,
  #[arg(long, default_value = "captures")]
  output: PathBuf,
  #[arg(long, value_parser = clap::value_parser!(u32).range(1..), help = "Exit after N frames; headless defaults to 48 for reaction, 1 otherwise")]
  frames: Option<u32>,
  #[arg(
    long,
    default_value_t = 8.0,
    help = "Animation time for deterministic headless captures"
  )]
  time: f32,
  #[arg(long, help = "Hide the control panel")]
  no_ui: bool,
  #[arg(long, help = "Open the resource inspector on startup")]
  inspect: bool,
  #[arg(long, conflicts_with_all = ["headless", "capture_all"], help = "Save a window screenshot including UI to a PNG path")]
  screenshot: Option<PathBuf>,
  #[arg(long, help = "Cycle scenes every twelve seconds")]
  tour: bool,
  #[arg(long, help = "Enable Vulkan validation layers")]
  debug: bool,
  #[arg(long, help = "Print the scene catalog")]
  list: bool,
}

pub fn run(default_scene: Option<Scene>) -> Result<()> {
  #[cfg(target_os = "macos")]
  if launch_with_homebrew_vulkan()? {
    return Ok(());
  }
  env_logger::Builder::from_env(
    env_logger::Env::default().default_filter_or("warn,vk_graph_example=info"),
  )
  .init();
  let args = Args::parse();
  ensure!(args.time.is_finite(), "--time must be finite");
  if args.list {
    for scene in Scene::ALL {
      println!(
        "{:<12} {:<22} {}",
        scene.slug(),
        scene.title(),
        scene.feature()
      );
    }
    return Ok(());
  }
  let settings = Settings {
    scene: args.scene.or(default_scene).unwrap_or(Scene::Materials),
    show_ui: !args.no_ui,
    show_graph: args.inspect,
    ..Settings::default()
  };
  if args.headless || args.capture_all {
    return capture(&args, settings);
  }
  run_window(args, settings)
}

#[cfg(target_os = "macos")]
fn launch_with_homebrew_vulkan() -> Result<bool> {
  if std::env::var_os("VK_SPECTRA_DRIVER_READY").is_some() {
    return Ok(false);
  }
  let Some(prefix) = ["/opt/homebrew", "/usr/local"].into_iter().find(|prefix| {
    std::path::Path::new(prefix)
      .join("lib/libvulkan.dylib")
      .exists()
  }) else {
    return Ok(false);
  };
  let mut command = std::process::Command::new(std::env::current_exe()?);
  command
    .args(std::env::args_os().skip(1))
    .env("VK_SPECTRA_DRIVER_READY", "1");
  let mut paths = vec![PathBuf::from(prefix).join("lib")];
  if let Some(existing) = std::env::var_os("DYLD_LIBRARY_PATH") {
    paths.extend(std::env::split_paths(&existing));
  }
  command.env("DYLD_LIBRARY_PATH", std::env::join_paths(paths)?);
  let icd = PathBuf::from(prefix).join("opt/molten-vk/etc/vulkan/icd.d/MoltenVK_icd.json");
  if std::env::var_os("VK_DRIVER_FILES").is_none()
    && std::env::var_os("VK_ICD_FILENAMES").is_none()
    && icd.exists()
  {
    command.env("VK_DRIVER_FILES", icd);
  }
  let status = command
    .status()
    .context("launch with Homebrew Vulkan loader")?;
  ensure!(status.success(), "Vulkan application exited with {status}");
  Ok(true)
}

fn capture(args: &Args, mut settings: Settings) -> Result<()> {
  std::fs::create_dir_all(&args.output).context("create capture directory")?;
  let device = Device::create(DeviceInfo::builder().debug(args.debug))
    .context("create Vulkan device; install a Vulkan driver or MoltenVK")?;
  let mut renderer = Renderer::new(&device)?;
  let mut pool = HashPool::new(&device);
  let scenes = if args.capture_all {
    Scene::ALL.to_vec()
  } else {
    vec![settings.scene]
  };
  settings.render_scale = 1.0;
  for scene in scenes {
    settings.scene = scene;
    renderer.reset_simulation();
    let target = std::sync::Arc::new(Image::create(
      &device,
      ImageInfo::image_2d(
        args.width,
        args.height,
        vk::Format::R8G8B8A8_UNORM,
        vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::TRANSFER_SRC,
      ),
    )?);
    let readback = std::sync::Arc::new(Buffer::create(
      &device,
      BufferInfo::host_mem(
        u64::from(args.width) * u64::from(args.height) * 4,
        vk::BufferUsageFlags::TRANSFER_DST,
      ),
    )?);
    let frames = args
      .frames
      .unwrap_or(if scene == Scene::Reaction { 48 } else { 1 });
    for frame_index in 0 .. frames {
      let mut graph = Graph::default();
      let target_node = graph.bind_resource(&target);
      renderer.render(
        &mut graph,
        target_node,
        [args.width, args.height],
        &settings,
        args.time + frame_index as f32 / 60.0,
        1.0 / 60.0,
      )?;
      if frame_index + 1 == frames {
        let buffer_node = graph.bind_resource(&readback);
        graph.copy_image_to_buffer(target_node, buffer_node);
        graph
          .begin_cmd()
          .debug_name("Readback / GPU to CPU")
          .resource_access(buffer_node, AccessType::HostRead)
          .record_cmd(|_| {});
      }
      graph.finalize().queue_submit(&mut pool, 0, 0)?.wait()?;
    }
    let pixels = Buffer::mapped_slice(&readback);
    let mean = pixels
      .as_chunks::<4>()
      .0
      .iter()
      .map(|pixel| f64::from(pixel[0]) + f64::from(pixel[1]) + f64::from(pixel[2]))
      .sum::<f64>()
      / (f64::from(args.width) * f64::from(args.height) * 3.0);
    ensure!(mean > 1.0, "{} produced a nearly black image", scene.slug());
    let path = args.output.join(format!("{}.png", scene.slug()));
    image::save_buffer(
      &path,
      pixels,
      args.width,
      args.height,
      image::ColorType::Rgba8,
    )
    .with_context(|| format!("save {}", path.display()))?;
    println!(
      "{}  {}x{}  frames={}  mean={mean:.1}",
      path.display(),
      args.width,
      args.height,
      frames
    );
  }
  Ok(())
}

fn run_window(args: Args, mut settings: Settings) -> Result<()> {
  let window = Window::builder()
    .debug(args.debug)
    .v_sync(true)
    .window(|attributes| {
      attributes
        .with_title("VK / SPECTRA · vk-graph playground")
        .with_inner_size(LogicalSize::new(args.width, args.height))
    })
    .build()
    .context("create Vulkan window")?;
  let device_name = window
    .device
    .physical
    .properties_v1_0
    .device_name
    .to_string();
  let mut renderer = Renderer::new(&window.device)?;
  let mut egui = Egui::new(&window.device, &window);
  let mut previous_frame = Instant::now();
  let mut time = 0.0_f32;
  let mut fps = 60.0_f32;
  let mut frame_count = 0_u32;
  let mut cursor = [0.0_f64; 2];
  let mut rotating = false;
  let mut failure = None;
  let mut tour_time = 0.0;
  let mut pending_screenshot: Option<(std::sync::Arc<Buffer>, u32, u32, vk::Format)> = None;
  let screenshot_frame = args.frames.map_or(8, |limit| (limit - 1).min(8));
  window
    .run(|mut frame| {
      if let Some((buffer, width, height, format)) = pending_screenshot.take() {
        let result = Device::wait_idle(frame.device)
          .map_err(anyhow::Error::from)
          .and_then(|()| {
            let mut pixels = Buffer::mapped_slice(&buffer).to_vec();
            if matches!(
              format,
              vk::Format::B8G8R8A8_UNORM | vk::Format::B8G8R8A8_SRGB
            ) {
              for pixel in pixels.as_chunks_mut::<4>().0 {
                pixel.swap(0, 2);
              }
            }
            if let Some(path) = &args.screenshot {
              if let Some(parent) = path
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
              {
                std::fs::create_dir_all(parent)?;
              }
              image::save_buffer(path, &pixels, width, height, image::ColorType::Rgba8)?;
              println!("Window screenshot: {}", path.display());
            }
            Ok(())
          });
        if let Err(error) = result {
          failure = Some(error);
          frame.exit();
          return;
        }
      }
      if args.frames.is_some_and(|limit| frame_count >= limit) {
        frame.exit();
        return;
      }
      let now = Instant::now();
      let delta = (now - previous_frame).as_secs_f32().min(0.1);
      previous_frame = now;
      fps = fps * 0.92 + delta.max(0.0001).recip() * 0.08;
      if !settings.paused {
        time += delta * settings.speed;
        tour_time += delta;
      }
      if args.tour && tour_time >= 12.0 {
        settings.scene = Scene::ALL[(settings.scene as usize + 1) % Scene::ALL.len()];
        tour_time = 0.0;
      }
      for event in frame.events {
        if let Event::WindowEvent { event, .. } = event {
          match event {
            WindowEvent::KeyboardInput { event, .. }
              if event.state == ElementState::Pressed && !event.repeat =>
            {
              if let PhysicalKey::Code(code) = event.physical_key {
                match code {
                  KeyCode::Escape => frame.exit(),
                  KeyCode::Space => settings.paused = !settings.paused,
                  KeyCode::KeyH => settings.show_ui = !settings.show_ui,
                  KeyCode::KeyG => settings.show_graph = !settings.show_graph,
                  KeyCode::KeyR => {
                    renderer.reset_simulation();
                    time = 0.0;
                  }
                  KeyCode::ArrowRight => {
                    settings.scene = Scene::ALL[(settings.scene as usize + 1) % 8]
                  }
                  KeyCode::ArrowLeft => {
                    settings.scene = Scene::ALL[(settings.scene as usize + 7) % 8]
                  }
                  KeyCode::Digit1 => settings.scene = Scene::Materials,
                  KeyCode::Digit2 => settings.scene = Scene::Nebula,
                  KeyCode::Digit3 => settings.scene = Scene::Aurora,
                  KeyCode::Digit4 => settings.scene = Scene::Ocean,
                  KeyCode::Digit5 => settings.scene = Scene::Tunnel,
                  KeyCode::Digit6 => settings.scene = Scene::Fractal,
                  KeyCode::Digit7 => settings.scene = Scene::Particles,
                  KeyCode::Digit8 => settings.scene = Scene::Reaction,
                  _ => {}
                }
              }
            }
            WindowEvent::MouseInput {
              button: MouseButton::Right,
              state,
              ..
            } => rotating = *state == ElementState::Pressed,
            WindowEvent::CursorMoved { position, .. } => {
              if rotating {
                settings.yaw -= (position.x - cursor[0]) as f32 * 0.005;
                settings.pitch =
                  (settings.pitch + (position.y - cursor[1]) as f32 * 0.005).clamp(-1.2, 1.2);
              }
              cursor = [position.x, position.y];
            }
            WindowEvent::MouseWheel { delta, .. }
              if !settings.show_ui || cursor[0] > 300.0 * frame.window.scale_factor() =>
            {
              let amount = match delta {
                MouseScrollDelta::LineDelta(_, vertical) => *vertical,
                MouseScrollDelta::PixelDelta(position) => position.y as f32 * 0.02,
              };
              settings.distance = (settings.distance - amount * 0.3).clamp(3.0, 14.0);
            }
            _ => {}
          }
        }
      }
      let output = match renderer.render(
        frame.graph,
        frame.swapchain_image,
        [frame.width, frame.height],
        &settings,
        time,
        delta,
      ) {
        Ok(output) => output,
        Err(error) => {
          failure = Some(error);
          frame.exit();
          return;
        }
      };
      if settings.show_ui {
        let hdr = egui.register_texture(output.hdr);
        let bloom = egui.register_texture(output.bloom);
        egui.run(
          frame.window,
          frame.events,
          frame.swapchain_image,
          frame.graph,
          |ui| {
            ui::draw(
              ui,
              &mut settings,
              &output,
              [hdr, bloom],
              fps,
              time,
              &device_name,
              &mut renderer,
            );
          },
        );
      }
      if args.screenshot.is_some() && frame_count == screenshot_frame {
        let info = frame.graph.resource(frame.swapchain_image).info;
        let result = (|| -> Result<_> {
          ensure!(
            info.usage.contains(vk::ImageUsageFlags::TRANSFER_SRC),
            "surface does not support screenshot readback"
          );
          ensure!(
            matches!(
              info.format,
              vk::Format::R8G8B8A8_UNORM
                | vk::Format::R8G8B8A8_SRGB
                | vk::Format::B8G8R8A8_UNORM
                | vk::Format::B8G8R8A8_SRGB
            ),
            "screenshot requires an RGBA8 or BGRA8 surface"
          );
          let buffer = std::sync::Arc::new(Buffer::create(
            frame.device,
            BufferInfo::host_mem(
              u64::from(frame.width) * u64::from(frame.height) * 4,
              vk::BufferUsageFlags::TRANSFER_DST,
            ),
          )?);
          let node = frame.graph.bind_resource(&buffer);
          frame
            .graph
            .copy_image_to_buffer(frame.swapchain_image, node);
          frame
            .graph
            .begin_cmd()
            .debug_name("Window screenshot / host read")
            .resource_access(node, AccessType::HostRead)
            .record_cmd(|_| {});
          Ok((buffer, frame.width, frame.height, info.format))
        })();
        match result {
          Ok(pending) => pending_screenshot = Some(pending),
          Err(error) => {
            failure = Some(error);
            frame.exit();
            return;
          }
        }
      }
      frame_count += 1;
    })
    .context("run window event loop")?;
  if let Some(error) = failure {
    return Err(error);
  }
  Ok(())
}
