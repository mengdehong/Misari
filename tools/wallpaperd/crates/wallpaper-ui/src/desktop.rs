use crate::{
    App as Model, Effects, Message, Page, Zoom, controls::Controls, engine, motion, palette,
    services, view,
};
use futures::StreamExt;
use gpui::{
    App, AppContext, Bounds, Context, FocusHandle, IntoElement, KeystrokeEvent, Render,
    ScrollHandle, TitlebarOptions, Window, WindowBounds, WindowOptions, point, px, rgb, rgba, size,
};
use gpui_component::{Root, Theme, ThemeMode};
use serde_json::json;
use std::{
    cell::RefCell,
    rc::Rc,
    time::{Duration, Instant},
};

pub(crate) struct Desktop {
    pub model: Model,
    pub controls: Controls,
    pub focus: FocusHandle,
    pub grid_scroll: ScrollHandle,
    pub page_scroll: ScrollHandle,
    pub detail_scroll: ScrollHandle,
    pub queue_scroll: ScrollHandle,
    pub filter_scroll: ScrollHandle,
    pending_focus: Option<String>,
    runtime: tokio::runtime::Handle,
    inbox: async_channel::Sender<Message>,
}

impl Desktop {
    fn new(
        page: Option<&str>,
        runtime: tokio::runtime::Handle,
        inbox: (
            async_channel::Sender<Message>,
            async_channel::Receiver<Message>,
        ),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (model, boot) = Model::new(page);
        let (tx, rx) = inbox;
        cx.spawn_in(window, async move |this, cx| {
            while let Ok(message) = rx.recv().await {
                if this
                    .update_in(cx, |this, window, cx| this.dispatch(message, window, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();

        let window_handle = window.window_handle();
        cx.observe_keystrokes(move |this, event, window, cx| {
            if window.window_handle() == window_handle {
                this.key(event, window, cx);
            }
        })
        .detach();

        let ticks = tx.clone();
        runtime.spawn(async move {
            let mut timer = tokio::time::interval_at(
                tokio::time::Instant::now() + Duration::from_secs(2),
                Duration::from_secs(2),
            );
            timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                timer.tick().await;
                if ticks.send(Message::Tick).await.is_err() {
                    break;
                }
            }
        });

        let this = Self {
            model,
            controls: Controls::default(),
            focus: cx.focus_handle(),
            grid_scroll: ScrollHandle::new(),
            page_scroll: ScrollHandle::new(),
            detail_scroll: ScrollHandle::new(),
            queue_scroll: ScrollHandle::new(),
            filter_scroll: ScrollHandle::new(),
            pending_focus: None,
            runtime,
            inbox: tx,
        };
        window.focus(&this.focus, cx);
        this.start(boot);
        this
    }

    fn start(&self, effects: Effects) {
        for mut work in effects.0 {
            let inbox = self.inbox.clone();
            self.runtime.spawn(async move {
                while let Some(message) = work.next().await {
                    if inbox.send(message).await.is_err() {
                        break;
                    }
                }
            });
        }
    }

    pub fn dispatch(&mut self, message: Message, window: &mut Window, cx: &mut Context<Self>) {
        match message {
            Message::Focus(id) => {
                if !self.controls.focus(&id, window, cx) {
                    self.pending_focus = Some(id);
                    cx.notify();
                }
                return;
            }
            Message::ScrollGrid(offset) => {
                self.grid_scroll
                    .set_offset(point(px(0.0), px(-offset * self.scale())));
                self.grid_scrolled(window, cx);
                cx.notify();
                return;
            }
            Message::ExpireNotice(now)
                if self
                    .model
                    .notice
                    .as_ref()
                    .is_none_or(|notice| notice.expires_at > now) =>
            {
                return;
            }
            Message::Navigate(page) if page != self.model.page => {
                self.page_scroll.set_offset(point(px(0.0), px(0.0)));
                self.filter_scroll.set_offset(point(px(0.0), px(0.0)));
                self.reset_grid();
            }
            Message::Search(_) | Message::Sort(_) | Message::Page(_)
                if !self.model.page.is_remote() =>
            {
                self.reset_grid()
            }
            Message::Select(ref id) if self.model.selected.as_deref() != Some(id) => {
                self.detail_scroll.set_offset(point(px(0.0), px(0.0)));
            }
            _ => {}
        }

        let previous_notice = self.model.notice.as_ref().map(|notice| notice.expires_at);
        let ambient = self.model.ambient.clone();
        let accent = self.model.accent;
        let effects = self.model.update(message);
        self.start(effects);
        if let Some(deadline) = self.model.notice.as_ref().map(|notice| notice.expires_at)
            && Some(deadline) != previous_notice
        {
            let inbox = self.inbox.clone();
            self.runtime.spawn(async move {
                tokio::time::sleep_until(deadline.into()).await;
                let _ = inbox.send(Message::ExpireNotice(Instant::now())).await;
            });
        }
        for image in self.model.previews.take_retired() {
            let _ = window.drop_image(image);
        }
        if ambient != self.model.ambient
            && let Some(image) = ambient
        {
            let _ = window.drop_image(image);
        }
        if accent != self.model.accent {
            Theme::update(cx, |theme| set_accent(theme, self.model.accent));
        }
        cx.notify();
    }

    fn reset_grid(&mut self) {
        self.grid_scroll.set_offset(point(px(0.0), px(0.0)));
        self.model.grid_offset = 0.0;
    }

    pub fn scale(&self) -> f32 {
        f32::from(self.model.ui_scale) / 100.0
    }

    pub fn grid_scrolled(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let offset = (-f32::from(self.grid_scroll.offset().y) / self.scale()).max(0.0);
        if (offset - self.model.grid_offset).abs() >= 0.5 {
            self.dispatch(Message::GridScrolled(offset), window, cx);
        }
    }

    fn key(&mut self, event: &KeystrokeEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let modifiers = event.keystroke.modifiers;
        let control = modifiers.control && !modifiers.alt && !modifiers.platform;
        let zoom = if control {
            match key {
                "=" | "+" => Some(Zoom::In),
                "-" => Some(Zoom::Out),
                "0" => Some(Zoom::Reset),
                _ => None,
            }
        } else {
            None
        };
        if let Some(zoom) = zoom {
            self.dispatch(Message::Zoom(zoom), window, cx);
            return;
        }
        if event.action.is_some() {
            return;
        }
        let message = if control {
            match key {
                "1" => Message::Navigate(Page::Library),
                "2" => Message::Navigate(Page::Discover),
                "3" => Message::Navigate(Page::Workshop),
                "4" => Message::Navigate(Page::Downloads),
                "5" => Message::Navigate(Page::Playlists),
                "6" => Message::Navigate(Page::Displays),
                "7" => Message::Navigate(Page::Settings),
                "f" => Message::Focus("search".into()),
                "i" => Message::Import(modifiers.shift),
                "r" => Message::Refresh,
                "p" => {
                    let paused = !self
                        .model
                        .playback_targets()
                        .iter()
                        .all(|name| self.model.state["outputs"][name]["paused"] == true);
                    Message::Playback(json!({"paused":paused}))
                }
                _ => return,
            }
        } else if key == "escape" && !modifiers.modified() {
            Message::Escape
        } else if matches!(key, "up" | "down" | "left" | "right")
            && !modifiers.modified()
            && self.model.page == Page::Library
            && self.controls.in_grid(window, cx)
        {
            self.navigate_library(key, window, cx);
            return;
        } else {
            return;
        };
        self.dispatch(message, window, cx);
    }

    fn navigate_library(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let filtered = self.model.filtered();
        let items = &filtered[self.model.library_page(filtered.len())];
        if items.is_empty() {
            return;
        }
        let columns = self.model.grid.columns;
        let step = match key {
            "left" => -1,
            "right" => 1,
            "up" => -(columns as isize),
            _ => columns as isize,
        };
        let next = items
            .iter()
            .position(|item| Some(crate::strv(item, "id")) == self.model.selected.as_deref())
            .map_or(0, |index| {
                index.saturating_add_signed(step).min(items.len() - 1)
            });
        let id = crate::strv(items[next], "id").to_owned();
        self.grid_scroll.scroll_to_item(next / columns);
        self.dispatch(Message::Select(id.clone()), window, cx);
        self.controls.focus(&format!("asset-{id}"), window, cx);
    }
}

impl Render for Desktop {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        window.set_rem_size(px(16.0 * self.scale()));
        if self.model.theme_fade.is_some() {
            cx.on_next_frame(window, |this, window, cx| {
                this.dispatch(Message::ThemeFrame(Instant::now()), window, cx);
            });
        }
        let view = view::render(self, window, cx);
        if let Some(id) = self.pending_focus.take() {
            self.controls.focus(&id, window, cx);
        }
        view
    }
}

fn set_accent(theme: &mut Theme, accent: gpui::Hsla) {
    let colors = &mut theme.colors;
    colors.primary = accent;
    colors.primary_foreground = rgb(palette::BG).into();
    colors.button_primary = accent;
    colors.button_primary_foreground = colors.primary_foreground;
    colors.button_primary_hover = accent.opacity(0.95);
    colors.button_primary_active = accent.opacity(0.82);
    colors.ring = accent;
    colors.selection = accent.opacity(0.35);
    colors.caret = accent;
}

fn theme(cx: &mut App) {
    Theme::change(ThemeMode::Dark, None, cx);
    Theme::set_scrollbar_mode(gpui_component::scroll::ScrollbarMode::Hover, cx);
    Theme::update(cx, |theme| {
        theme.font_family = "Noto Sans CJK SC".into();
        theme.font_size = px(14.0);
        let colors = &mut theme.colors;
        colors.background = rgb(palette::BG).into();
        colors.foreground = rgb(palette::TEXT).into();
        colors.muted_foreground = rgb(palette::MUTED).into();
        colors.border = rgba(palette::LINE).into();
        colors.popover = rgb(palette::PANEL).into();
        colors.secondary = rgb(palette::CARD).into();
        colors.input = rgb(palette::CARD).into();
        colors.button_secondary = rgba(0x717c9227).into();
        colors.button_secondary_hover = rgba(0x717c9245).into();
        colors.button_secondary_active = rgba(0x717c9230).into();
        colors.button_secondary_foreground = colors.foreground;
        colors.button_hover = rgba(0x717c9230).into();
        colors.button_active = rgba(0x717c9240).into();
        colors.accent = rgba(0x717c9240).into();
        colors.accent_foreground = colors.foreground;
        set_accent(theme, palette::default_accent());
    });
}

pub fn run(page: Option<String>, diagnose: bool) -> anyhow::Result<()> {
    // SAFETY: startup initializes the environment before creating the UI or Steam worker.
    unsafe {
        std::env::set_var("SteamAppId", "431960");
        std::env::set_var("SteamGameId", "431960");
    }
    if diagnose {
        let report = json!({"engine":engine::diagnose(),"steam":services::diagnose()});
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }
    let inbox = async_channel::bounded(64);
    let activate = inbox.0.clone();
    let _instance = match engine::single_instance(page.clone(), move |name| {
        Page::from_name(name).is_none_or(|page| activate.try_send(Message::Navigate(page)).is_ok())
    }) {
        Ok(Some(file)) => file,
        Ok(None) => return Ok(()),
        Err(error) => {
            rfd::MessageDialog::new()
                .set_title("无法打开 Misari 壁纸")
                .set_description(error)
                .set_level(rfd::MessageLevel::Error)
                .show();
            return Ok(());
        }
    };

    let reduced = engine::reduced_motion();
    motion::set_reduced(reduced);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let handle = runtime.handle().clone();
    let error = Rc::new(RefCell::new(None));
    let startup_error = error.clone();
    gpui_platform::application()
        .with_assets(gpui_kit_assets::AllAssets)
        .run(move |cx| {
            cx.set_reduce_motion(reduced);
            gpui_component::init(cx);
            gpui_component::set_locale("zh-CN");
            theme(cx);
            let bounds = Bounds::centered(None, size(px(1440.0), px(960.0)), cx);
            let options = WindowOptions {
                app_id: Some("io.misari.wallpaper".into()),
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(1080.0), px(720.0))),
                titlebar: Some(TitlebarOptions {
                    title: Some("Misari · 壁纸".into()),
                    ..Default::default()
                }),
                ..Default::default()
            };
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            let open = cx.open_window(options, |window, cx| {
                let desktop = cx.new(|cx| Desktop::new(page.as_deref(), handle, inbox, window, cx));
                cx.new(|cx| Root::new(desktop, window, cx))
            });
            match open {
                Ok(_) => cx.activate(true),
                Err(error) => {
                    startup_error.replace(Some(error));
                    cx.quit();
                }
            }
        });
    runtime.shutdown_background();
    error.take().map_or(Ok(()), Err)
}
