//! The tray and its panel share the main window's single headset session.
use super::{App, Command, MainWindow, MoreKey, Page, Tray, TrayPanel, TrayStyle, tray_icon};
use slint::{
    CloseRequestResponse, ComponentHandle,
    winit_030::{EventResult, WinitWindowAccessor, winit::event::WindowEvent},
};
use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};

#[cfg(windows)]
pub(super) mod windows;

#[derive(Clone, Copy, PartialEq)]
struct IconKey {
    style: TrayStyle,
    online: bool,
    levels: [(i32, bool); 2],
}

pub(super) struct DesktopTray {
    pub icon: Tray,
    pub panel: TrayPanel,
    previous: Cell<Option<IconKey>>,
}

pub(super) fn bind_close(ui: &MainWindow) {
    let window = ui.as_weak();
    ui.window().on_close_requested(move || {
        if let Some(ui) = window.upgrade()
            && ui.get_tray_available()
            && ui.get_close_to_tray()
        {
            // Never put an active or unconfirmed locate tone in the background.
            // A close during playback requests Stop and keeps the dialog visible.
            ui.invoke_dismiss_find();
            if ui.get_find_open() {
                return CloseRequestResponse::KeepWindowShown;
            }
            ui.set_hidden_to_tray(true);
        } else {
            let _ = slint::quit_event_loop();
        }
        CloseRequestResponse::HideWindow
    });
}

fn show_main(ui: &MainWindow, page: Option<Page>) {
    if !ui.get_find_open()
        && let Some(page) = page
    {
        ui.set_picker(false);
        ui.set_about(false);
        ui.set_editing_gesture(false);
        ui.set_editing_more(MoreKey::None);
        ui.set_page(page);
    }
    ui.set_hidden_to_tray(false);
    let _ = ui.show();
    ui.window().set_minimized(false);
    ui.window().with_winit_window(|w| w.focus_window());
}

pub(super) fn sync_panel(panel: &TrayPanel, ui: &MainWindow) {
    panel.set_rounded(ui.get_rounded());
    panel.set_theme_mode(ui.get_theme_mode());
    panel.set_animations(ui.get_motion_enabled());
    panel.set_headline(ui.get_headline());
    panel.set_status(ui.get_status());
    panel.set_connected(ui.get_connected());
    panel.set_connecting(ui.get_connecting());
    panel.set_scanning(ui.get_scanning());
    panel.set_has_device(ui.get_has_device());
    panel.set_left(ui.get_left());
    panel.set_right(ui.get_right());
    panel.set_case_level(ui.get_case_level());
    panel.set_anc_mode(ui.get_anc_mode());
    panel.set_anc_strength(ui.get_anc_strength());
    panel.set_anc_busy(ui.get_anc_busy());
    panel.set_anc_warning(ui.get_anc_warning());
    panel.set_anc_summary(ui.get_anc_summary());
    panel.set_eq_name(ui.get_eq_name());
    panel.set_eq_slot(ui.get_eq_slot());
    panel.set_eq_ready(ui.get_eq_ready());
    panel.set_eq_options(ui.get_eq_options());
    panel.set_eq_busy(ui.get_eq_busy());
    panel.set_eq_warning(ui.get_eq_warning());
}

pub(super) fn bind_controls(panel: &TrayPanel, ui: &MainWindow) {
    let open = |page| {
        let window = ui.as_weak();
        let panel = panel.as_weak();
        move || {
            if let Some(panel) = panel.upgrade() {
                let _ = panel.hide();
            }
            if let Some(ui) = window.upgrade() {
                show_main(&ui, page);
            }
        }
    };
    panel.on_open_main(open(None));
    panel.on_settings(open(Some(Page::Settings)));
    panel.on_noise(open(Some(Page::Noise)));
    panel.on_sound(open(Some(Page::Sound)));
    let window = ui.as_weak();
    panel.on_primary(move || {
        if let Some(ui) = window.upgrade()
            && !ui.get_find_open()
            && !ui.get_scanning()
        {
            ui.invoke_primary();
        }
    });
    let window = ui.as_weak();
    panel.on_set_anc(move |mode| {
        if let Some(ui) = window.upgrade()
            && ui.get_connected()
            && !ui.get_find_open()
            && !ui.get_anc_busy()
            && ui.get_anc_mode() > 0
        {
            ui.invoke_set_anc(mode);
        }
    });
    let window = ui.as_weak();
    panel.on_set_eq(move |slot| {
        if let Some(ui) = window.upgrade()
            && ui.get_connected()
            && !ui.get_find_open()
            && ui.get_eq_ready()
            && !ui.get_eq_busy()
        {
            ui.invoke_set_eq(slot);
        }
    });
    let weak = panel.as_weak();
    panel.on_dismiss(move || {
        if let Some(panel) = weak.upgrade() {
            let _ = panel.hide();
        }
    });
}

// Slint registers the icon asynchronously. Without an SNI host, closing to
// the tray would leave the user with no way to bring the window back.
#[cfg(target_os = "linux")]
fn tray_host_available() -> bool {
    const WATCHER: &str = "org.kde.StatusNotifierWatcher";
    let query = || -> zbus::Result<bool> {
        let bus = zbus::blocking::connection::Builder::session()?
            .method_timeout(Duration::from_millis(500))
            .build()?;
        let reply = bus.call_method(
            Some(WATCHER),
            "/StatusNotifierWatcher",
            Some("org.freedesktop.DBus.Properties"),
            "Get",
            &(WATCHER, "IsStatusNotifierHostRegistered"),
        )?;
        let value = reply.body().deserialize::<zbus::zvariant::OwnedValue>()?;
        Ok(bool::try_from(value).unwrap_or(false))
    };
    query().unwrap_or(false)
}

impl DesktopTray {
    pub fn new() -> Option<Self> {
        #[cfg(target_os = "linux")]
        if !tray_host_available() {
            return None;
        }
        let panel = TrayPanel::new().ok()?;
        let icon = Tray::new().ok()?;
        icon.show().ok()?;
        Some(Self {
            icon,
            panel,
            previous: Cell::default(),
        })
    }

    pub fn sync(&self, ui: &MainWindow) {
        let left = ui.get_left();
        let right = ui.get_right();
        let key = IconKey {
            style: ui.get_tray_style(),
            online: ui.get_connected(),
            levels: [&left, &right].map(|r| (r.level, r.charging)),
        };
        if self.previous.replace(Some(key)) != Some(key) {
            self.icon.set_status_icon(
                tray_icon::render(key.style, key.online, &left, &right, &ui.get_case_level())
                    .unwrap_or_default(),
            );
        }
        if ui.get_find_open() {
            if self.panel.window().is_visible() {
                let _ = self.panel.hide();
            }
            if ui.get_hidden_to_tray() {
                show_main(ui, None);
            }
        } else if self.panel.window().is_visible() {
            sync_panel(&self.panel, ui);
        }
    }

    fn open(app: &App, from_icon: bool) {
        let (Some(tray), Some(ui)) = (&app.tray, app.window.upgrade()) else {
            return;
        };
        if ui.get_find_open() {
            show_main(&ui, None);
            return;
        }
        let panel = &tray.panel;
        sync_panel(panel, &ui);
        panel.invoke_prepare();
        #[cfg(windows)]
        windows::position(panel, from_icon);
        #[cfg(not(windows))]
        let _ = from_icon;
        if panel.show().is_err() {
            show_main(&ui, None);
            return;
        }
        panel.window().with_winit_window(|w| {
            #[cfg(windows)]
            {
                use slint::winit_030::winit::platform::windows::WindowExtWindows;
                w.set_skip_taskbar(true);
            }
            w.focus_window();
        });
        app.read_audio(Page::Overview, true);
    }

    pub fn bind(&self, app: &Rc<App>, ui: &MainWindow) {
        let tray = &self.icon;
        bind_controls(&self.panel, ui);
        let last_blur = Rc::new(Cell::new(None));
        let blur = last_blur.clone();
        let panel = self.panel.as_weak();
        self.panel.window().on_winit_window_event(move |_, event| {
            if let WindowEvent::Focused(false) = event {
                blur.set(Some(Instant::now()));
                // Defer the hide until Winit finishes dispatching the event.
                let panel = panel.clone();
                slint::Timer::single_shot(Duration::ZERO, move || {
                    if let Some(panel) = panel.upgrade()
                        && panel.window().is_visible()
                        && panel
                            .window()
                            .with_winit_window(|w| !w.has_focus())
                            .unwrap_or(true)
                    {
                        let _ = panel.hide();
                    }
                });
            }
            EventResult::Propagate
        });
        let weak = Rc::downgrade(app);
        let last_click = Cell::new(None::<Instant>);
        tray.on_activate_icon(move || {
            let Some(app) = weak.upgrade() else { return };
            let Some(tray) = &app.tray else { return };
            let now = Instant::now();
            #[cfg(windows)]
            let interval = windows::double_click_time();
            #[cfg(not(windows))]
            let interval = Duration::from_millis(450);
            if last_click
                .replace(Some(now))
                .is_some_and(|t| now.duration_since(t) <= interval)
            {
                last_click.set(None);
                tray.panel.invoke_open_main();
            } else if tray.panel.window().is_visible()
                || last_blur
                    .get()
                    .is_some_and(|t| now.duration_since(t) < Duration::from_millis(170))
            {
                // Explorer may have taken focus just before delivering the click.
                let _ = tray.panel.hide();
            } else {
                Self::open(&app, true);
            }
        });
        let weak = Rc::downgrade(app);
        let open = move || {
            if let Some(app) = weak.upgrade() {
                Self::open(&app, false);
            }
        };
        ui.on_open_panel(open.clone());
        tray.on_open_panel(open);

        let panel = self.panel.as_weak();
        tray.on_open_window(move || {
            if let Some(panel) = panel.upgrade() {
                panel.invoke_open_main();
            }
        });
        let panel = self.panel.as_weak();
        tray.on_open_settings(move || {
            if let Some(panel) = panel.upgrade() {
                panel.invoke_settings();
            }
        });
        let window = ui.as_weak();
        tray.on_show_about(move || {
            if let Some(ui) = window.upgrade() {
                show_main(&ui, Some(ui.get_page()));
                if !ui.get_find_open() {
                    ui.set_about(true);
                }
            }
        });
        let weak = Rc::downgrade(app);
        tray.on_refresh(move || {
            if let Some(app) = weak.upgrade() {
                app.run(Command::Refresh);
            }
        });
        tray.on_quit(|| {
            let _ = slint::quit_event_loop();
        });
    }
}
