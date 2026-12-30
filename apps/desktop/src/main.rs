#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use buds_session::{AncMode, AncStatus, Command, EqStatus, Phase, State, System};
use presenter::Selection;
use slint::{ComponentHandle, Weak};
use std::{cell::RefCell, rc::Rc};
use tokio::sync::{mpsc, watch};

slint::include_modules!();
#[cfg(windows)]
mod autostart;
mod find;
mod gestures;
mod more;
mod preferences;
mod presenter;
mod product_art;
mod startup;
#[cfg(test)]
mod tests;
mod tray;
mod tray_icon;

// Slint honors reduced motion for its built-in animations. Mirror the same
// setting for the GPU viewer and for effects that read animation-tick().
#[cfg(windows)]
fn animations_enabled() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW,
    };
    let mut enabled = 1_i32;
    // SAFETY: this read-only action writes one Win32 BOOL to the supplied pointer.
    let ok = unsafe {
        SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut enabled).cast(), 0)
    };
    ok == 0 || enabled != 0
}

struct App {
    window: Weak<MainWindow>,
    tray: Option<tray::DesktopTray>,
    selection: RefCell<Selection>,
    prefs: RefCell<preferences::Preferences>,
    live: watch::Receiver<State>,
    commands: mpsc::Sender<Command>,
}

impl App {
    fn redraw(&self) {
        if let Some(window) = self.window.upgrade() {
            #[cfg(windows)]
            window.set_system_animations(animations_enabled());
            let was_online = window.get_connected();
            let state = self.live.borrow();
            if let Some(address) = state.active.or(state.waiting_for) {
                self.selection.borrow_mut().selected = Some(address);
            }
            presenter::render(
                &window,
                self.tray.as_ref().map(|tray| &tray.icon),
                &mut self.selection.borrow_mut(),
                &state,
            );
            let remembered = self.prefs.borrow_mut().remember(&state);
            drop(state);
            if remembered {
                window.set_last_device(self.prefs.borrow().last_label().into());
                window.invoke_save_preferences();
            }
            if let Some(tray) = &self.tray {
                tray.sync(&window);
            }
            // Entering a page and connecting while it is already open are
            // distinct events. Do not poll audio settings on battery pushes.
            if !was_online && window.get_connected() {
                // Includes the first successful manual connection when there
                // was no remembered device at startup.
                #[cfg(any(windows, target_os = "linux"))]
                if window.get_auto_connect() {
                    self.run(Command::AutoConnect(self.prefs.borrow().last_device));
                }
                if self
                    .tray
                    .as_ref()
                    .is_some_and(|tray| tray.panel.window().is_visible())
                {
                    self.read_audio(Page::Overview, true);
                } else {
                    window.invoke_ensure_audio();
                }
            }
        }
    }

    fn read_audio(&self, page: Page, only_missing: bool) {
        let (anc, eq) = {
            let state = self.live.borrow();
            if state.phase != Phase::Connected {
                return;
            }
            (state.anc, state.eq)
        };
        if matches!(page, Page::Overview | Page::Noise)
            && !anc.busy()
            && anc != AncStatus::Unsupported
            && (!only_missing || anc == AncStatus::Idle)
        {
            self.run(Command::ReadAnc);
        }
        if matches!(page, Page::Overview | Page::Sound)
            && !eq.busy()
            && eq != EqStatus::Unsupported
            && (!only_missing || eq == EqStatus::Idle)
        {
            self.run(Command::ReadEq);
        }
    }

    fn run(&self, command: Command) {
        if self.commands.try_send(command).is_err()
            && let Some(window) = self.window.upgrade()
        {
            if matches!(command, Command::StopFind) {
                window.set_find_phase(FindPhase::Unconfirmed);
            } else if matches!(command, Command::CheckFind | Command::StartFind(_)) {
                window.set_find_phase(FindPhase::Failed);
            } else if matches!(command, Command::SetAnc(_) | Command::ReadAnc) {
                window.set_anc_hint("操作未发送，请稍后刷新模式。".into());
                window.set_anc_warning(true);
            } else if matches!(command, Command::ReadEq | Command::SetEq(_)) {
                window.set_eq_hint("操作未发送，请稍后刷新音效。".into());
                window.set_eq_warning(true);
            } else if matches!(command, Command::ReadMore | Command::SetMore(_)) {
                window.set_more_hint("操作未发送，请稍后刷新设置。".into());
                window.set_more_warning(true);
            } else if matches!(command, Command::ReadGestures | Command::SetGesture(_)) {
                window.set_gesture_hint("操作未发送，请稍后刷新手势。".into());
                window.set_gesture_warning(true);
            } else {
                window.set_footer("操作未发送，请稍后再试。".into());
            }
        }
    }

    fn activate(&self, index: Option<usize>) {
        let command = {
            let mut view = self.selection.borrow_mut();
            let state = self.live.borrow();
            if matches!(state.phase, Phase::Connecting | Phase::Connected) {
                Command::Disconnect
            } else {
                let target = match index {
                    Some(i) => view.visible(&state).get(i).copied(),
                    None => view.selected_device(&state),
                };
                if let Some(device) = target {
                    let address = device.address;
                    view.selected = Some(address);
                    Command::Connect(address)
                } else {
                    Command::Scan
                }
            }
        };
        self.run(command);
    }

    fn bind(self: &Rc<Self>, ui: &MainWindow) {
        // Apply immediately. During a hover animation winit can resync the
        // minimized property from the OS before Slint's next frame.
        let window = ui.as_weak();
        ui.on_minimize_window(move || {
            if let Some(ui) = window.upgrade() {
                ui.invoke_dismiss_find();
                ui.window().set_minimized(true);
            }
        });
        let app = self.clone();
        ui.on_sync_state(move || app.redraw());
        let app = self.clone();
        ui.on_scan(move || app.run(Command::Scan));
        let app = self.clone();
        ui.on_primary(move || app.activate(None));
        let app = self.clone();
        ui.on_choose(move |i| app.activate(Some(i as usize)));
        let app = self.clone();
        ui.on_refresh(move || {
            app.run(Command::Refresh);
            app.read_audio(Page::Overview, false);
        });
        let app = self.clone();
        ui.on_ensure_audio(move || {
            if let Some(window) = app.window.upgrade() {
                app.read_audio(window.get_page(), true);
            }
        });
        let app = self.clone();
        ui.on_read_anc(move || app.run(Command::ReadAnc));
        let app = self.clone();
        ui.on_read_eq(move || app.run(Command::ReadEq));
        let app = self.clone();
        ui.on_read_gestures(move || app.run(Command::ReadGestures));
        let app = self.clone();
        ui.on_read_more(move || app.run(Command::ReadMore));
        let app = self.clone();
        let send_find = move |phase, command| {
            if let Some(ui) = app.window.upgrade() {
                ui.set_find_phase(phase);
            }
            app.run(command);
        };
        let check = send_find.clone();
        ui.on_check_find(move || check(FindPhase::Checking, Command::CheckFind));
        let stop = send_find.clone();
        ui.on_stop_find(move || stop(FindPhase::Stopping, Command::StopFind));
        ui.on_start_find(move |left, right| {
            send_find(FindPhase::Starting, find::confirmed(left, right))
        });
        let app = self.clone();
        ui.on_set_more(move |key, value| {
            if let Some(change) = more::change(key, value) {
                app.run(Command::SetMore(change));
            }
        });
        let app = self.clone();
        ui.on_set_gesture(move |edit, value| {
            if let Some(change) = gestures::change(&edit, value) {
                app.run(Command::SetGesture(change));
            }
        });
        let app = self.clone();
        ui.on_set_eq(move |index| {
            if let Ok(slot) = u8::try_from(index) {
                app.run(Command::SetEq(slot));
            }
        });
        let app = self.clone();
        ui.on_set_anc(move |index| {
            if let Some(mode) = u8::try_from(index).ok().and_then(AncMode::from_index) {
                app.run(Command::SetAnc(mode));
            }
        });
        let app = self.clone();
        ui.on_filter(move |all| {
            app.selection.borrow_mut().all = all;
            app.redraw();
        });
        #[cfg(windows)]
        {
            let window = self.window.clone();
            ui.on_bluetooth_settings(move || {
                use std::os::windows::process::CommandExt;
                if std::process::Command::new("explorer.exe")
                    .arg("ms-settings:bluetooth")
                    .creation_flags(0x0800_0000)
                    .spawn()
                    .is_err()
                    && let Some(ui) = window.upgrade()
                {
                    ui.set_footer("请在 Windows 设置中打开“蓝牙和设备”。".into());
                }
            });
        }
    }
}

#[cfg(target_os = "linux")]
fn linux_window() -> Result<MainWindow, slint::PlatformError> {
    // Match winit's display selection. Only native Wayland needs EGL for
    // transparent corners. Keep X11 usable without an OpenGL driver.
    let wayland = ["WAYLAND_DISPLAY", "WAYLAND_SOCKET"]
        .iter()
        .any(|key| std::env::var_os(key).is_some_and(|value| !value.is_empty()));
    let backend = std::env::var("SLINT_BACKEND")
        .unwrap_or_default()
        .to_lowercase();
    if backend.is_empty() {
        let renderer = if wayland { "femtovg" } else { "software" };
        slint::BackendSelector::new()
            .renderer_name(renderer.into())
            .select()?;
    }
    let ui = MainWindow::new()?;
    // softbuffer on Wayland uses XRGB. An explicit software override
    // should retain solid corners instead of showing black cutouts.
    if wayland
        && matches!(
            backend.as_str(),
            "software" | "sw" | "winit-software" | "winit-sw"
        )
    {
        ui.set_rounded(false);
    }
    Ok(ui)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_time()
        .build()?;
    #[cfg(windows)]
    let at_login = std::env::args_os().skip(1).any(|arg| arg == "--autostart");
    #[cfg(target_os = "linux")]
    let ui = linux_window()?;
    #[cfg(not(target_os = "linux"))]
    let ui = MainWindow::new()?;
    #[cfg(windows)]
    if tray::windows::wake_existing(&ui, at_login) {
        return Ok(());
    }
    #[cfg(windows)]
    ui.set_system_animations(animations_enabled());
    let prefs = preferences::Preferences::load();
    ui.set_theme_mode(prefs.theme);
    ui.set_animations(prefs.animations);
    ui.set_tray_style(prefs.tray_style);
    ui.set_close_to_tray(prefs.close_to_tray);
    ui.set_start_hidden(prefs.start_hidden);
    ui.set_auto_connect(prefs.auto_connect);
    ui.set_last_device(prefs.last_label().into());
    #[cfg(windows)]
    autostart::bind(&ui);
    let tray = tray::DesktopTray::new();
    ui.set_tray_available(tray.is_some());
    let hidden = prefs.start_hidden && tray.is_some();
    ui.set_hidden_to_tray(hidden);
    product_art::install(&ui);
    let (commands, live) = {
        let _guard = runtime.enter();
        buds_session::start(System)
    };
    let mut events = live.clone();
    let app = Rc::new(App {
        window: ui.as_weak(),
        tray,
        selection: RefCell::new(Selection::default()),
        prefs: RefCell::new(prefs),
        commands,
        live,
    });
    app.bind(&ui);
    #[cfg(any(windows, target_os = "linux"))]
    if ui.get_auto_connect()
        && let Some(address) = app.prefs.borrow().last_device
    {
        app.run(Command::AutoConnect(Some(address)));
    }
    if let Some(tray) = &app.tray {
        tray.bind(&app, &ui);
    }
    let window = ui.as_weak();
    let weak = Rc::downgrade(&app);
    ui.on_save_preferences(move || {
        if let (Some(ui), Some(app)) = (window.upgrade(), weak.upgrade()) {
            let mut prefs = app.prefs.borrow_mut();
            prefs.theme = ui.get_theme_mode();
            prefs.animations = ui.get_animations();
            prefs.tray_style = ui.get_tray_style();
            prefs.close_to_tray = ui.get_close_to_tray();
            prefs.start_hidden = ui.get_start_hidden();
            if prefs.auto_connect != ui.get_auto_connect() {
                prefs.auto_connect = ui.get_auto_connect();
                #[cfg(any(windows, target_os = "linux"))]
                app.run(Command::AutoConnect(
                    prefs.last_device.filter(|_| prefs.auto_connect),
                ));
            }
            ui.set_save_error(prefs.save().is_err());
            if let Some(tray) = &app.tray {
                tray.sync(&ui);
            }
        }
    });
    app.redraw();
    let window = ui.as_weak();
    runtime.spawn(async move {
        while events.changed().await.is_ok() {
            if window
                .upgrade_in_event_loop(|ui| ui.invoke_sync_state())
                .is_err()
            {
                break;
            }
        }
    });

    tray::bind_close(&ui);
    if !hidden {
        ui.show()?;
    }
    let result = slint::run_event_loop();
    let pending = ui.get_find_open();
    runtime.block_on(find::shutdown(&app.commands, app.live.clone(), pending));
    result?;
    Ok(())
}
