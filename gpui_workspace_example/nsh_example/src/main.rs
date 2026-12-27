mod counter;
mod rust_demo;

mod layers;
mod switch;
mod theme;
mod trading;
mod watchlist;

use std::{
  cell::RefCell,
  path::{Path, PathBuf},
  rc::Rc,
};

use gpui_kit::{
  assets::Assets,
  base::StyledExt,
  component::{
    ActiveTheme, Icon, IconName, Sizable, Theme, ThemeMode, WindowExt,
    button::{Button, ButtonVariants},
    h_flex,
    input::{Input, InputEvent, InputState},
    notification::Notification,
    popover::Popover,
    resizable::{h_resizable, resizable_panel},
    sidebar::{Sidebar, SidebarGroup, SidebarHeader, SidebarMenu, SidebarMenuItem},
    switch::Switch,
    v_flex,
  },
  prelude::FluentBuilder,
  *,
};
use nsh::{App as NshApp, AppOptions, AppView, AssetBase, Bundle};

const TICKET: IconName = IconName::FileText;

#[derive(Clone, Copy, PartialEq)]
enum Layout {
  Split,
  Single(usize),
}

struct Pane {
  title: SharedString,
  view: Option<Entity<AppView>>,
}

struct Shell {
  bundle: PathBuf,
  panes: Vec<Pane>,
  layout: Layout,
  search: Entity<InputState>,
  desk: trading::Desk,
  _theme: Subscription,
  _search: Subscription,
  _desk: Task<()>,
  _confirms: Task<()>,
}

impl Shell {
  fn new(bundle: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
    let search = cx.new(|cx| InputState::new(window, cx).placeholder("Symbol, Enter selects"));
    let search_events = cx.subscribe_in(
      &search,
      window,
      |this: &mut Shell, search, event: &InputEvent, window, cx| {
        if let InputEvent::PressEnter { .. } = event {
          let symbol = search.read(cx).value().to_string();
          this.select(&symbol, window, cx);
        }
      },
    );
    let theme = cx.observe_global::<Theme>(|this: &mut Shell, cx| this.apply_theme(cx));
    let mut desk = trading::watch();
    let follow = cx.spawn(async move |this, cx| {
      while desk.changed().await.is_ok() {
        let now = desk.borrow_and_update().clone();
        if this
          .update(cx, |this, cx| {
            this.desk = now;
            cx.notify();
          })
          .is_err()
        {
          break;
        }
      }
    });
    let confirms = cx.spawn_in(window, async move |this, cx| {
      let Some(mut confirms) = trading::confirms() else {
        return;
      };
      while let Some(request) = confirms.recv().await {
        if this
          .update_in(cx, |_, window, cx| confirm(request, window, cx))
          .is_err()
        {
          break;
        }
      }
    });
    let mut shell = Shell {
      bundle,
      panes: Vec::new(),
      layout: Layout::Split,
      search,
      desk: trading::desk(),
      _theme: theme,
      _search: search_events,
      _desk: follow,
      _confirms: confirms,
    };
    for title in ["Ticket A", "Ticket B"] {
      let view = shell.open_app(window, cx);
      shell.panes.push(Pane {
        title: title.into(),
        view,
      });
    }
    shell
  }

  fn open_app(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<Entity<AppView>> {
    open_app(&self.bundle, window, cx)
  }

  fn apply_theme(&mut self, cx: &mut Context<Self>) {
    let theme = cx.theme();
    let (nsh_theme, appearance) = (theme::nsh_theme(theme), theme::appearance(theme.mode));
    for view in self.panes.iter().filter_map(|pane| pane.view.clone()) {
      view.update(cx, |view, cx| {
        view.set_theme(Some(nsh_theme.clone()), cx);
        view.set_appearance(appearance, cx);
      });
    }
    cx.notify();
  }

  fn toggle_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let mode = if cx.theme().mode.is_dark() {
      ThemeMode::Light
    } else {
      ThemeMode::Dark
    };
    Theme::change(mode, Some(window), cx);
  }

  fn select(&mut self, symbol: &str, window: &mut Window, cx: &mut Context<Self>) {
    if let Err(err) = trading::select(symbol) {
      window.push_notification(Notification::new().message(err), cx);
    }
  }

  fn toggle_layers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let shown = layers::shown(cx);
    cx.set_global(layers::Layers(!shown));
    window.refresh();
  }

  fn set_violet(&mut self, violet: bool, window: &mut Window, cx: &mut Context<Self>) {
    let registry = gpui_kit::component::ThemeRegistry::global(cx);
    let (light, dark) = if violet {
      let themes = registry.themes();
      match (themes.get("Violet Light"), themes.get("Violet Dark")) {
        (Some(light_theme), Some(dark_theme)) => (light_theme.clone(), dark_theme.clone()),
        _ => return,
      }
    } else {
      (
        registry.default_light_theme().clone(),
        registry.default_dark_theme().clone(),
      )
    };
    let mode = cx.theme().mode;
    let theme = Theme::global_mut(cx);
    theme.light_theme = light;
    theme.dark_theme = dark;
    Theme::change(mode, Some(window), cx);
  }

  fn toggle_pane(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
    if self.panes[index].view.take().is_none() {
      self.panes[index].view = self.open_app(window, cx);
    }
    cx.notify();
  }

  fn positions_popover(&self, summary: String) -> impl IntoElement {
    let desk = self.desk.clone();
    Popover::new("positions")
      .anchor(Anchor::TopRight)
      .trigger(
        Button::new("positions-button")
          .small()
          .ghost()
          .label(format!("Positions: {summary}"))
          .icon(IconName::ChevronDown),
      )
      .content(move |_, _, cx| {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let heading = |text: &'static str| div().text_xs().text_color(muted).child(text);
        v_flex()
          .w(px(340.))
          .gap_2()
          .text_sm()
          .child(heading("Positions"))
          .children(trading::SYMBOLS.map(|(symbol, price)| {
            let shares = desk
              .positions
              .iter()
              .find(|position| position.symbol == symbol)
              .map_or(0, |position| position.shares);
            h_flex()
              .justify_between()
              .child(symbol)
              .child(format!("{shares:+} · ${:.2}", shares as f64 * price))
          }))
          .child(heading("Orders, all tickets"))
          .children(desk.orders.iter().map(|order| {
            let (side, color) = match order.side {
              trading::Side::Buy => ("Buy", theme.chart_bullish),
              trading::Side::Sell => ("Sell", theme.chart_bearish),
            };
            h_flex()
              .gap_2()
              .child(div().text_color(muted).child(format!("#{}", order.id)))
              .child(div().text_color(color).child(side))
              .child(format!(
                "{} {} at ${:.2}",
                order.quantity, order.symbol, order.price
              ))
          }))
          .when(desk.orders.is_empty(), |container| {
            container.child(div().text_color(muted).child("None yet"))
          })
          .child(
            div()
              .pt_2()
              .border_t_1()
              .border_color(theme.border)
              .text_xs()
              .text_color(muted)
              .child(
                "A GPUI Kit popover of the host, drawn above the NSH tickets. Click outside or \
                 press Esc to close it.",
              ),
          )
      })
  }

  fn pane(&self, index: usize, cx: &mut Context<Self>) -> impl IntoElement {
    let pane = &self.panes[index];
    let theme = cx.theme();
    let open = pane.view.is_some();
    let orders = match self.desk.orders.len() {
      1 => "1 order".to_owned(),
      order_count => format!("{order_count} orders"),
    };
    let session = if open {
      format!("{} ${:.2} · {orders}", self.desk.symbol, self.desk.price)
    } else {
      "Closed".to_owned()
    };
    v_flex()
      .size_full()
      .border_1()
      .border_color(theme.border)
      .rounded(theme.radius_lg)
      .overflow_hidden()
      .child(
        h_flex()
          .h(px(36.))
          .pl_3()
          .pr_1()
          .gap_2()
          .border_b_1()
          .border_color(theme.border)
          .bg(theme.title_bar)
          .child(Icon::new(TICKET).small().text_color(theme.muted_foreground))
          .child(div().text_sm().font_medium().child(pane.title.clone()))
          .child(
            div()
              .flex_1()
              .min_w_0()
              .truncate()
              .text_xs()
              .text_color(theme.muted_foreground)
              .child(session),
          )
          .child(
            Button::new(("close", index))
              .ghost()
              .xsmall()
              .icon(if open {
                IconName::Close
              } else {
                IconName::Plus
              })
              .tooltip(if open { "Close ticket" } else { "Open ticket" })
              .on_click(
                cx.listener(move |this, _, window, cx| this.toggle_pane(index, window, cx)),
              ),
          ),
      )
      .child(match &pane.view {
        Some(view) => div()
          .relative()
          .flex_1()
          .min_h_0()
          .child(view.clone())
          .when(layers::shown(cx), |container| {
            container.child(layers::nsh_overlay(cx))
          }),
        None => div()
          .flex_1()
          .flex()
          .items_center()
          .justify_center()
          .text_color(theme.muted_foreground)
          .child("Closed: its engine stopped. Open starts argument new one."),
      })
  }
}

impl Render for Shell {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    let layout = self.layout;
    let item = |label: &'static str, target: Layout, cx: &mut Context<Self>| {
      let shell = cx.entity().downgrade();
      SidebarMenuItem::new(label)
        .active(layout == target)
        .on_click(move |_, _, cx| {
          let _ = shell.update(cx, |this, cx| {
            this.layout = target;
            cx.notify();
          });
        })
    };
    let menu = SidebarMenu::new().children([
      item("Both tickets", Layout::Split, cx).icon(IconName::LayoutDashboard),
      item("Ticket A", Layout::Single(0), cx).icon(TICKET),
      item("Ticket B", Layout::Single(1), cx).icon(TICKET),
    ]);
    let watchlist = SidebarMenu::new().children(trading::SYMBOLS.map(|(symbol, price)| {
      let shell = cx.entity().downgrade();
      SidebarMenuItem::new(symbol)
        .active(self.desk.symbol == symbol)
        .suffix(move |_, cx| {
          div()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(format!("${price:.2}"))
        })
        .on_click(move |_, window, cx| {
          let _ = shell.update(cx, |this, cx| this.select(symbol, window, cx));
        })
    }));
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let orders = v_flex()
      .gap_1()
      .px_2()
      .child(
        div()
          .text_xs()
          .text_color(muted)
          .child("Orders, all tickets"),
      )
      .children(self.desk.orders.iter().map(|order| {
        let (side, color) = match order.side {
          trading::Side::Buy => ("Buy", theme.chart_bullish),
          trading::Side::Sell => ("Sell", theme.chart_bearish),
        };
        h_flex()
          .gap_1()
          .text_xs()
          .child(div().text_color(muted).child(format!("#{}", order.id)))
          .child(div().text_color(color).child(side))
          .child(format!("{} {}", order.quantity, order.symbol))
      }))
      .when(self.desk.orders.is_empty(), |container| {
        container.child(div().text_xs().text_color(muted).child("None yet"))
      });
    let positions = if self.desk.positions.is_empty() {
      "No positions".to_owned()
    } else {
      self
        .desk
        .positions
        .iter()
        .map(|position| format!("{} {:+}", position.symbol, position.shares))
        .collect::<Vec<_>>()
        .join(" · ")
    };
    let dark = theme.mode.is_dark();
    let shown = layers::shown(cx);
    let toolbar = h_flex()
      .gap_2()
      .child(div().w(px(200.)).child(Input::new(&self.search).small()))
      .child(
        Button::new("mode")
          .small()
          .outline()
          .label(if dark { "Light" } else { "Dark" })
          .on_click(cx.listener(|this, _, window, cx| this.toggle_mode(window, cx))),
      )
      .child(
        Button::new("violet")
          .small()
          .outline()
          .label("Violet theme")
          .on_click(cx.listener(|this, _, window, cx| this.set_violet(true, window, cx))),
      )
      .child(
        Button::new("default")
          .small()
          .outline()
          .label("Default theme")
          .on_click(cx.listener(|this, _, window, cx| this.set_violet(false, window, cx))),
      )
      .child(
        Switch::new("layers")
          .small()
          .checked(shown)
          .label("Show layers")
          .on_change(cx.listener(|this, _: &bool, window, cx| this.toggle_layers(window, cx))),
      )
      .child(
        Button::new("dialog")
          .small()
          .primary()
          .label("Dialog")
          .on_click(|_, window, cx| {
            window.open_dialog(cx, |dialog, _, _| {
              dialog
                .title("A GPUI Kit dialog")
                .child("It draws above the NSH surfaces, which keep running.")
            });
            window.push_notification(
              Notification::new().message("A notification above the surfaces"),
              cx,
            );
          }),
      )
      .child(div().flex_1())
      .child(self.positions_popover(positions));
    let content = match layout {
      Layout::Split => h_resizable("panes")
        .child(resizable_panel().child(div().size_full().pr_2().child(self.pane(0, cx))))
        .child(resizable_panel().child(div().size_full().pl_2().child(self.pane(1, cx))))
        .into_any_element(),
      Layout::Single(index) => self.pane(index, cx).into_any_element(),
    };
    let legend = h_flex()
      .gap_4()
      .child(layers::legend_item("GPUI Kit host", cx.theme().border, cx))
      .child(layers::legend_item(
        "NSH app (TSX)",
        layers::nsh_colors(cx).0,
        cx,
      ))
      .child(layers::legend_item(
        "GPUI widget inside the NSH app",
        layers::widget_colors(cx).0,
        cx,
      ));
    h_flex()
      .size_full()
      .bg(cx.theme().background)
      .text_color(cx.theme().foreground)
      .child(
        Sidebar::new("sidebar")
          .w(px(220.))
          .header(SidebarHeader::new().child("NSH + GPUI Kit"))
          .child(SidebarGroup::new("Embedded apps").child(menu))
          .child(SidebarGroup::new("Watchlist").child(watchlist))
          .footer(orders),
      )
      .child(
        v_flex()
          .flex_1()
          .min_w_0()
          .h_full()
          .p_3()
          .gap_3()
          .child(toolbar)
          .child(div().flex_1().min_h_0().child(content))
          .when(shown, |container| container.child(legend)),
      )
  }
}

fn confirm(request: trading::Confirm, window: &mut Window, cx: &mut App) {
  let answer = Rc::new(RefCell::new(Some(request.answer)));
  let reply = |answer: &RefCell<Option<_>>, yes: bool| {
    if let Some(answer) = answer.borrow_mut().take() {
      let _: Result<(), bool> = tokio::sync::oneshot::Sender::send(answer, yes);
    }
  };
  let message = SharedString::from(request.message);
  window.open_alert_dialog(cx, move |alert, _, _| {
    let (ok, cancel, close) = (answer.clone(), answer.clone(), answer.clone());
    alert
      .title("Place this order?")
      .description(message.clone())
      .confirm()
      .ok_text("Place order")
      .on_ok(move |_, _, _| {
        reply(&ok, true);
        true
      })
      .on_cancel(move |_, _, _| {
        reply(&cancel, false);
        true
      })
      .on_close(move |_, _, _| reply(&close, false))
  });
}

fn open_app(path: &Path, window: &mut Window, cx: &mut App) -> Option<Entity<AppView>> {
  let bundle = match Bundle::read(path) {
    Ok(bundle) => bundle,
    Err(err) => {
      log::error!("cannot read {}: {err}", path.display());
      return None;
    }
  };
  let options = AppOptions {
    inline_root: true,
    asset_base: path
      .parent()
      .map(|dir| AssetBase::Directory(dir.join("assets"))),
    ..AppOptions::default()
  };
  let view = cx.new(|cx| AppView::new(options, window, cx));
  view
    .read(cx)
    .register_component(switch::NAME, std::rc::Rc::new(switch::HostSwitch::make));
  view.read(cx).register_component(
    watchlist::NAME,
    std::rc::Rc::new(watchlist::Watchlist::make),
  );
  let theme = cx.theme();
  let (nsh_theme, appearance) = (theme::nsh_theme(theme), theme::appearance(theme.mode));
  view.update(cx, |view, cx| {
    view.set_theme(Some(nsh_theme), cx);
    view.set_appearance(appearance, cx);
    view.on_error(|message| log::error!("embedded app: {message}"));
    view.load(NshApp::Js(bundle));
  });
  Some(view)
}

fn bundle_path() -> PathBuf {
  let arg = std::env::args_os()
    .skip(1)
    .find(|argument| argument != "--alone")
    .map(PathBuf::from);
  let path = arg.unwrap_or_else(|| Path::new(env!("OUT_DIR")).join("app"));
  if path.is_dir() {
    path.join("bundle.js")
  } else {
    path
  }
}

fn main() {
  if std::env::args().any(|argument| argument == "--rust") {
    rust_demo::run();
    return;
  }
  env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
  nsh::set_ui_sets(vec![nsh_base::registry(), trading::registry()]);
  let bundle = bundle_path();
  gpui_kit::application().with_assets(Assets).run(move |cx| {
    gpui_kit::init(cx);
    cx.set_global(layers::Layers(true));
    if let Err(err) = gpui_kit::component::ThemeRegistry::global_mut(cx)
      .load_themes_from_str(include_str!("../themes/violet.json"))
    {
      log::error!("violet theme: {err}");
    }
    cx.on_window_closed(|cx, _| {
      if cx.windows().is_empty() {
        cx.quit();
      }
    })
    .detach();
    let alone = std::env::args().any(|argument| argument == "--alone");
    let options = WindowOptions {
      window_bounds: Some(WindowBounds::centered(None, size(px(1280.), px(820.)), cx)),
      window_min_size: Some(if alone {
        size(px(360.), px(480.))
      } else {
        size(px(1160.), px(600.))
      }),
      titlebar: Some(TitlebarOptions {
        title: Some("NSH + GPUI Kit".into()),
        ..Default::default()
      }),
      inactive_frame_interval: None,
      ..Default::default()
    };
    let opening = if alone {
      let opening = cx.open_window(options, move |window, cx| {
        let view = open_app(&bundle, window, cx).expect("the bundle loads");
        window.focus(&view.focus_handle(cx), cx);
        view
      });
      cx.spawn(async move |_| opening.await.map(drop))
    } else {
      let opening = gpui_kit::open_window(options, cx, |window, cx| {
        cx.new(|cx| Shell::new(bundle, window, cx))
      });
      cx.spawn(async move |_| opening.await.map(drop))
    };
    cx.spawn(async move |cx| {
      opening.await.expect("argument window opens");
      cx.update(|cx| cx.activate(true));
    })
    .detach();
  });
}
