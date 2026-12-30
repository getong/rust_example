use vk_graph_egui::egui::{self, Color32, RichText};

use crate::{
  Scene, Settings,
  renderer::{RenderOutput, Renderer},
};

const CYAN: Color32 = Color32::from_rgb(91, 231, 223);
const MUTED: Color32 = Color32::from_rgb(123, 141, 163);
const BACKGROUND: Color32 = Color32::from_rgb(12, 17, 26);

#[allow(clippy::too_many_arguments)]
pub fn draw(
  root: &mut egui::Ui,
  settings: &mut Settings,
  output: &RenderOutput,
  textures: [egui::TextureId; 2],
  fps: f32,
  time: f32,
  device: &str,
  renderer: &mut Renderer,
) {
  let context = root.ctx().clone();
  let mut visuals = egui::Visuals::dark();
  visuals.panel_fill = BACKGROUND;
  visuals.window_fill = Color32::from_rgb(16, 23, 35);
  visuals.selection.bg_fill = Color32::from_rgb(26, 70, 78);
  visuals.selection.stroke.color = CYAN;
  context.set_visuals(visuals);
  egui::Panel::left("navigation")
    .exact_size(282.0)
    .resizable(false)
    .frame(egui::Frame::new().fill(BACKGROUND).inner_margin(20.0))
    .show_inside(root, |ui| {
      egui::ScrollArea::vertical().show(ui, |ui| {
        ui.add_space(8.0);
        ui.label(
          RichText::new("VK / SPECTRA")
            .size(26.0)
            .strong()
            .color(Color32::WHITE),
        );
        ui.label(
          RichText::new("A RENDER GRAPH PLAYGROUND")
            .size(10.0)
            .color(CYAN),
        );
        ui.add_space(20.0);
        ui.horizontal(|ui| {
          ui.label(RichText::new("LIVE COLLECTION").size(10.0).color(MUTED));
          ui.label(RichText::new("/ 08 SCENES").size(10.0).color(CYAN));
        });
        ui.add_space(9.0);
        for (index, scene) in Scene::ALL.into_iter().enumerate() {
          let selected = settings.scene == scene;
          let fill = if selected {
            Color32::from_rgb(22, 47, 58)
          } else {
            Color32::from_rgb(17, 24, 35)
          };
          egui::Frame::new()
            .fill(fill)
            .corner_radius(6.0)
            .inner_margin(10.0)
            .show(ui, |ui| {
              let response = ui.add_sized(
                [220.0, 27.0],
                egui::Button::new(
                  RichText::new(format!("{:02}   {}", index + 1, scene.title()))
                    .size(11.0)
                    .color(if selected {
                      CYAN
                    } else {
                      Color32::from_rgb(194, 204, 218)
                    }),
                )
                .frame(false),
              );
              if response.clicked() {
                settings.scene = scene;
              }
            });
          ui.add_space(4.0);
        }
        ui.add_space(13.0);
        ui.separator();
        ui.add_space(10.0);
        ui.label(
          RichText::new("OUTPUT / LIGHT & LENS")
            .size(10.0)
            .color(MUTED),
        );
        ui.add_space(7.0);
        ui.add(egui::Slider::new(&mut settings.exposure, 0.2 ..= 3.0).text("Exposure"));
        ui.add(egui::Slider::new(&mut settings.bloom, 0.0 ..= 2.0).text("Bloom"));
        ui.add(egui::Slider::new(&mut settings.aberration, 0.0 ..= 2.0).text("Lens fringe"));
        ui.add(egui::Slider::new(&mut settings.render_scale, 0.25 ..= 1.0).text("Resolution"));
        ui.add(egui::Slider::new(&mut settings.speed, 0.0 ..= 2.0).text("Time scale"));
        if settings.scene == Scene::Particles {
          ui.add(
            egui::Slider::new(&mut settings.particle_brightness, 0.1 ..= 2.0).text("Radiance"),
          );
        }
        if settings.scene == Scene::Reaction {
          ui.add(egui::Slider::new(&mut settings.feed, 0.0 ..= 1.0).text("Feed rate"));
          ui.add(egui::Slider::new(&mut settings.simulation_steps, 1 ..= 48).text("Steps/frame"));
          if ui.button("Reseed simulation").clicked() {
            renderer.reset_simulation();
          }
        }
        if settings.scene == Scene::Fractal {
          ui.checkbox(&mut settings.high_quality, "Fine ray marching");
        }
        if matches!(
          settings.scene,
          Scene::Materials | Scene::Particles | Scene::Fractal
        ) {
          ui.checkbox(&mut settings.orbit, "Orbit camera");
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
          if ui
            .button(if settings.paused { "Play" } else { "Pause" })
            .clicked()
          {
            settings.paused = !settings.paused;
          }
          ui.toggle_value(&mut settings.show_graph, "Inspect graph");
        });
        ui.add_space(12.0);
        ui.label(
          RichText::new("1-8  scene    SPACE  pause    H  hide")
            .size(10.0)
            .color(MUTED),
        );
        ui.label(
          RichText::new("RMB  orbit    WHEEL  zoom    R  reset")
            .size(10.0)
            .color(MUTED),
        );
      });
    });

  egui::Panel::top("scene_header")
    .frame(
      egui::Frame::new()
        .fill(Color32::from_rgba_unmultiplied(8, 13, 23, 200))
        .inner_margin(egui::Margin::symmetric(28, 20)),
    )
    .show_inside(root, |ui| {
      ui.horizontal(|ui| {
        ui.vertical(|ui| {
          ui.label(
            RichText::new(format!(
              "EXPERIMENT {:02} / VK-GRAPH",
              settings.scene as usize + 1
            ))
            .size(10.0)
            .color(CYAN),
          );
          ui.add_space(6.0);
          ui.label(
            RichText::new(settings.scene.title())
              .size(29.0)
              .strong()
              .color(Color32::WHITE),
          );
          ui.label(
            RichText::new(settings.scene.subtitle())
              .size(12.0)
              .color(MUTED),
          );
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
          ui.label(
            RichText::new(format!("{fps:.0} FPS"))
              .size(18.0)
              .monospace()
              .color(CYAN),
          );
        });
      });
    });
  egui::Panel::bottom("telemetry")
    .frame(
      egui::Frame::new()
        .fill(Color32::from_rgba_unmultiplied(8, 13, 23, 215))
        .inner_margin(egui::Margin::symmetric(24, 14)),
    )
    .show_inside(root, |ui| {
      ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("VULKAN").color(CYAN).size(10.0));
        ui.label(
          RichText::new(format!(
            "  {device}  /  {} x {}  /  {} passes + UI  /  t {time:06.2}s",
            output.resolution[0], output.resolution[1], output.command_count
          ))
          .size(10.0)
          .color(MUTED),
        );
      });
      ui.add_space(4.0);
      ui.label(
        RichText::new(settings.scene.feature())
          .size(9.0)
          .color(MUTED),
      );
    });

  if settings.show_graph {
    egui::Window::new("GRAPH / RESOURCE INSPECTOR")
      .default_width(340.0)
      .anchor(egui::Align2::RIGHT_TOP, [-18.0, 132.0])
      .resizable(true)
      .vscroll(true)
      .show(&context, |ui| {
        ui.label(RichText::new("Declared dependencies").strong().color(CYAN));
        ui.label(
          RichText::new("Logical recording order; vk-graph may merge or reorder commands.")
            .size(11.0)
            .color(MUTED),
        );
        ui.add_space(8.0);
        for (index, pass) in output.passes.iter().enumerate() {
          ui.label(
            RichText::new(format!("{:02}  {pass}", index + 1))
              .monospace()
              .size(10.0),
          );
          if index + 1 != output.passes.len() {
            ui.label(RichText::new("      |").color(CYAN).size(9.0));
          }
        }
        ui.label(
          RichText::new("      |\n      egui -> swapchain -> present")
            .color(CYAN)
            .monospace()
            .size(10.0),
        );
        ui.add_space(10.0);
        ui.separator();
        ui.label(RichText::new("HDR SCENE / RGBA16F").size(10.0).color(MUTED));
        let width = ui.available_width().min(320.0);
        let aspect = output.resolution[0] as f32 / output.resolution[1] as f32;
        ui.image((textures[0], egui::vec2(width, width / aspect)));
        ui.label(
          RichText::new("BLOOM / HALF RESOLUTION")
            .size(10.0)
            .color(MUTED),
        );
        ui.image((textures[1], egui::vec2(width, width / aspect)));
        ui.add_space(8.0);
        ui.label(
          RichText::new(
            "Compute writes -> sampled reads\nStorage buffer -> vertex reads\nColor/depth -> \
             composite -> present\nTransient images -> LazyPool reuse",
          )
          .monospace()
          .size(10.0)
          .color(MUTED),
        );
      });
  }
}
