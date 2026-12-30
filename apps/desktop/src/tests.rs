use super::*;
use buds_session::EarPosition;
use i_slint_backend_testing::{TestingBackend, TestingBackendOptions};
use slint::{Model, PhysicalSize};

/// Optionally export the actual Slint render for visual review.
fn snapshot(window: &impl ComponentHandle, name: &str) {
    let pixels = window.window().take_snapshot().unwrap();
    let width = pixels.width() as usize;
    let last = pixels.as_slice().len() - 1;
    let square = window.window().is_maximized() || window.window().is_fullscreen();
    for corner in [0, width - 1, last + 1 - width, last] {
        assert_eq!(
            pixels.as_slice()[corner].a,
            if square { 255 } else { 0 },
            "{name} corner {corner}"
        );
    }
    // Cropping the entire perimeter would also leave the corners transparent.
    assert_eq!(pixels.as_slice()[width / 2].a, 255, "{name} top edge");
    assert_eq!(
        pixels.as_slice()[last - width / 2].a,
        255,
        "{name} bottom edge"
    );
    if name.starts_with("tray-") {
        assert_eq!((pixels.width(), pixels.height()), (376, 450));
    } else {
        assert!(pixels.width() >= 760 && pixels.height() >= 550);
    }
    if let Some(dest) = std::env::var_os("OBUDS_PREVIEWS") {
        let file = std::path::PathBuf::from(dest).join(format!("{name}.png"));
        let mut encoder = png::Encoder::new(
            std::fs::File::create(file).unwrap(),
            pixels.width(),
            pixels.height(),
        );
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder
            .write_header()
            .unwrap()
            .write_image_data(pixels.as_bytes())
            .unwrap();
    }
}

fn click(ui: &impl ComponentHandle, x: f32, y: f32) {
    tap(ui, x, y);
    ui.window()
        .dispatch_event(slint::platform::WindowEvent::PointerExited);
}

fn press(ui: &impl ComponentHandle, key: slint::platform::Key) {
    use slint::platform::WindowEvent;
    let text: slint::SharedString = key.into();
    ui.window()
        .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
    ui.window()
        .dispatch_event(WindowEvent::KeyReleased { text });
}

fn tap(ui: &impl ComponentHandle, x: f32, y: f32) {
    use slint::platform::{PointerEventButton, WindowEvent};
    let position = slint::LogicalPosition::new(x, y);
    let button = PointerEventButton::Left;
    for e in [
        WindowEvent::PointerMoved { position },
        WindowEvent::PointerPressed { position, button },
        WindowEvent::PointerReleased { position, button },
    ] {
        ui.window().dispatch_event(e);
    }
}

fn exercise_panel(ui: &MainWindow, sent: &mut mpsc::Receiver<Command>) {
    let panel = TrayPanel::new().unwrap();
    let settle =
        || i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(300));
    tray::bind_controls(&panel, ui);
    tray::sync_panel(&panel, ui);
    panel.show().unwrap();
    panel.window().set_size(PhysicalSize::new(376, 450));
    panel.invoke_prepare();
    settle();
    assert!(panel.get_connected());
    assert_eq!(panel.get_left().level, ui.get_left().level);
    assert_eq!(panel.get_eq_options().row_count(), 6);
    panel.set_theme_mode(ThemeMode::Light);
    settle();
    snapshot(&panel, "tray-light");
    panel.set_theme_mode(ThemeMode::Dark);
    settle();
    snapshot(&panel, "tray-dark");
    ui.set_rounded(false);
    tray::sync_panel(&panel, ui);
    for surface in [ui.window(), panel.window()] {
        let frame = surface.take_snapshot().unwrap();
        assert_eq!(frame.as_slice()[0].a, 255);
    }
    ui.set_rounded(true);
    tray::sync_panel(&panel, ui);
    click(&panel, 63., 229.);
    settle();
    assert!(sent.try_recv().is_err());
    snapshot(&panel, "tray-levels");
    click(&panel, 146., 229.);
    assert_eq!(sent.try_recv().unwrap(), Command::SetAnc(AncMode::Medium));
    click(&panel, 188., 368.);
    assert_eq!(sent.try_recv().unwrap(), Command::SetEq(3));
    panel.set_eq_busy(true);
    click(&panel, 299., 368.);
    assert!(sent.try_recv().is_err());
    panel.set_connected(false);
    panel.set_status("已配对".into());
    settle();
    snapshot(&panel, "tray-offline");
    click(&panel, 63., 229.);
    assert!(sent.try_recv().is_err());
    press(&panel, slint::platform::Key::Escape);
    assert!(!panel.window().is_visible());

    // Close via the actual caption, then use the same action as the tray menu.
    tray::bind_close(ui);
    ui.set_tray_available(true);
    ui.set_close_to_tray(true);
    click(ui, 1032., 30.);
    assert!(ui.get_hidden_to_tray() && !ui.window().is_visible());
    tray::sync_panel(&panel, ui);
    panel.invoke_open_main();
    assert!(!ui.get_hidden_to_tray() && ui.window().is_visible());
    assert!(ui.get_connected() && sent.try_recv().is_err());
    ui.set_find_open(true);
    ui.set_find_phase(FindPhase::Ringing);
    settle();
    click(ui, 1032., 30.);
    assert_eq!(sent.try_recv().unwrap(), Command::StopFind);
    assert!(!ui.get_hidden_to_tray() && ui.window().is_visible());
    ui.set_find_open(false);
    ui.set_find_phase(FindPhase::Idle);
    settle();
}

fn exercise_settings(ui: &MainWindow) {
    let settle =
        || i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(300));
    let changes = Rc::new(RefCell::new(Vec::new()));
    let saved = changes.clone();
    ui.set_tray_available(true);
    let weak = ui.as_weak();
    ui.on_save_preferences(move || {
        let ui = weak.upgrade().unwrap();
        saved.borrow_mut().push((
            ui.get_theme_mode(),
            ui.get_animations(),
            ui.get_tray_style(),
            ui.get_close_to_tray(),
        ));
    });
    assert_eq!(ui.get_theme_mode(), ThemeMode::System);
    let system_dark = ui.get_dark_mode();
    let system_motion = ui.get_system_animations();
    click(ui, 80., 472.);
    settle();
    assert_eq!(ui.get_page(), Page::Settings);
    snapshot(ui, "settings-system");
    click(ui, 624., 215.);
    settle();
    assert_eq!(ui.get_theme_mode(), ThemeMode::Light);
    assert!(!ui.get_dark_mode());
    snapshot(ui, "settings-light");
    click(ui, 894., 215.);
    settle();
    assert_eq!(ui.get_theme_mode(), ThemeMode::Dark);
    assert!(ui.get_dark_mode());
    snapshot(ui, "settings-dark");
    ui.set_autostart_available(true);
    let weak = ui.as_weak();
    ui.on_set_autostart(move |enabled| weak.upgrade().unwrap().set_autostart(enabled));
    click(ui, 462., 43.);
    settle();
    assert!(!ui.get_autostart() && !ui.get_start_hidden() && !ui.get_auto_connect());
    assert_eq!(ui.get_last_device().as_str(), "OPPO Enco Free4（丹拿版）");
    click(ui, 996., 183.);
    assert!(ui.get_autostart());
    assert!(!ui.get_start_hidden() && !ui.get_auto_connect());
    ui.set_tray_available(false);
    click(ui, 996., 262.);
    assert!(!ui.get_start_hidden());
    ui.set_tray_available(true);
    click(ui, 996., 262.);
    assert!(ui.get_start_hidden());
    assert!(!ui.get_auto_connect());
    click(ui, 996., 398.);
    assert!(ui.get_auto_connect());
    settle();
    snapshot(ui, "startup-dark");
    ui.window().set_size(PhysicalSize::new(766, 554));
    settle();
    click(ui, 698., 171.);
    click(ui, 698., 250.);
    assert!(!ui.get_autostart() && !ui.get_start_hidden() && ui.get_auto_connect());
    settle();
    snapshot(ui, "startup-small");
    click(ui, 698., 386.);
    assert!(!ui.get_auto_connect());
    assert_eq!(changes.borrow().len(), 6);
    changes.borrow_mut().truncate(2);
    click(ui, 236., 38.);
    ui.window().set_size(PhysicalSize::new(1064, 606));
    settle();
    assert_eq!(ui.get_tray_style(), TrayStyle::Number);
    assert!(ui.get_close_to_tray());
    for (x, style) in [
        (812., TrayStyle::Logo),
        (896., TrayStyle::Battery),
        (980., TrayStyle::Dual),
    ] {
        click(ui, x, 467.);
        assert_eq!(ui.get_tray_style(), style);
    }
    click(ui, 996., 533.);
    assert!(!ui.get_close_to_tray());
    click(ui, 996., 348.);
    settle();
    assert!(!ui.get_animations() && !ui.get_motion_enabled());
    ui.set_system_animations(true);
    assert!(!ui.get_motion_enabled());
    ui.set_system_animations(false);
    click(ui, 996., 348.);
    settle();
    assert!(ui.get_animations() && !ui.get_motion_enabled());
    ui.set_system_animations(system_motion);
    ui.window().set_size(PhysicalSize::new(766, 554));
    ui.set_save_error(true);
    settle();
    snapshot(ui, "settings-small");
    ui.set_save_error(false);
    click(ui, 430., 434.);
    assert_eq!(ui.get_tray_style(), TrayStyle::Number);
    click(ui, 698., 500.);
    assert!(ui.get_close_to_tray());
    click(ui, 36., 104.);
    assert_eq!(ui.get_page(), Page::Overview);
    click(ui, 36., 468.);
    settle();
    assert_eq!(ui.get_page(), Page::Settings);
    click(ui, 155., 205.);
    settle();
    assert_eq!(ui.get_theme_mode(), ThemeMode::System);
    assert_eq!(ui.get_dark_mode(), system_dark);
    assert_eq!(
        changes.borrow().as_slice(),
        [
            (ThemeMode::Light, true, TrayStyle::Number, true),
            (ThemeMode::Dark, true, TrayStyle::Number, true),
            (ThemeMode::Dark, true, TrayStyle::Logo, true),
            (ThemeMode::Dark, true, TrayStyle::Battery, true),
            (ThemeMode::Dark, true, TrayStyle::Dual, true),
            (ThemeMode::Dark, true, TrayStyle::Dual, false),
            (ThemeMode::Dark, false, TrayStyle::Dual, false),
            (ThemeMode::Dark, true, TrayStyle::Dual, false),
            (ThemeMode::Dark, true, TrayStyle::Number, false),
            (ThemeMode::Dark, true, TrayStyle::Number, true),
            (ThemeMode::System, true, TrayStyle::Number, true),
        ]
    );
    click(ui, 36., 104.);
    ui.window().set_size(PhysicalSize::new(1064, 606));
    settle();
}

// Keep the second pass optional, as it requires a full software render.
fn dark_snapshot(ui: &MainWindow, name: &str) {
    if std::env::var_os("OBUDS_PREVIEWS").is_some() {
        let original = ui.get_theme_mode();
        ui.set_theme_mode(ThemeMode::Dark);
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(200));
        snapshot(ui, name);
        ui.set_theme_mode(original);
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(200));
    }
}

fn exercise_model(ui: &MainWindow) {
    use slint::platform::{PointerEventButton, WindowEvent};
    let settle =
        |ms| i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(ms));
    let before = ui.get_art_style();
    if before == ArtStyle::Fallback {
        ui.set_art_style(ArtStyle::Catalogue);
    }
    let deltas = Rc::new(RefCell::new(Vec::new()));
    let output = deltas.clone();
    let resets = Rc::new(std::cell::Cell::new(0));
    let input = Rc::new(RefCell::new(Vec::new()));
    let begin = input.clone();
    ui.on_begin_rotation(move || begin.borrow_mut().push("down"));
    let end = input.clone();
    ui.on_end_rotation(move || end.borrow_mut().push("up"));
    let motion = Rc::new(RefCell::new(Vec::new()));
    let changed = motion.clone();
    ui.on_motion_changed(move |allowed| changed.borrow_mut().push(allowed));
    let count = resets.clone();
    ui.on_rotate_model(move |dx, dy| output.borrow_mut().push((dx, dy)));
    ui.on_reset_model(move || count.set(count.get() + 1));
    let frame = std::env::var_os("OBUDS_MODEL_FRAME");
    if let Some(path) = &frame {
        ui.set_model_image(slint::Image::load_from_path(std::path::Path::new(path)).unwrap());
    }
    ui.set_model_ready(true);
    settle(200);
    assert!(ui.get_show_model());
    if frame.is_some() {
        snapshot(ui, "model-overview");
        dark_snapshot(ui, "model-overview-dark");
        ui.window().set_size(PhysicalSize::new(766, 554));
        settle(200);
        snapshot(ui, "model-small");
        ui.window().set_size(PhysicalSize::new(1920, 1032));
        settle(200);
        snapshot(ui, "model-max");
        ui.window().set_size(PhysicalSize::new(1064, 606));
        settle(200);
    }
    let position = slint::LogicalPosition::new(834., 165.);
    let button = PointerEventButton::Left;
    let send = |e| ui.window().dispatch_event(e);
    send(WindowEvent::PointerMoved { position });
    settle(220);
    if frame.is_some() {
        snapshot(ui, "model-hover");
    }
    send(WindowEvent::PointerPressed { position, button });
    send(WindowEvent::PointerMoved {
        position: slint::LogicalPosition::new(870., 147.),
    });
    let end = slint::LogicalPosition::new(896., 171.);
    send(WindowEvent::PointerMoved { position: end });
    send(WindowEvent::PointerReleased {
        position: end,
        button,
    });
    assert_eq!(*deltas.borrow(), [(36., -18.), (26., 24.)]);
    assert_eq!(*input.borrow(), ["down", "up"]);
    settle(600);
    tap(ui, 834., 165.);
    settle(60);
    tap(ui, 834., 165.);
    assert_eq!(resets.get(), 1);
    assert!(!ui.window().is_maximized());
    click(ui, 1028., 254.);
    settle(200);
    assert!(!ui.get_show_model());
    assert_eq!(motion.borrow().last(), Some(&false));
    click(ui, 993., 254.);
    settle(200);
    assert!(ui.get_show_model());
    assert_eq!(motion.borrow().last(), Some(&true));
    ui.set_animations(false);
    settle(20);
    assert_eq!(motion.borrow().last(), Some(&false));
    ui.set_animations(true);
    settle(20);
    assert_eq!(motion.borrow().last(), Some(&true));
    click(ui, 1028., 254.);
    ui.set_model_ready(false);
    settle(200);
    assert!(ui.get_show_model());
    ui.set_art_style(before);
    ui.set_model_image(Default::default());
}

fn exercise_prompt_volume(ui: &MainWindow, sent: &mut mpsc::Receiver<Command>) {
    use buds_session::MoreChange;
    use slint::platform::{Key, PointerEventButton, WindowEvent};
    let button = PointerEventButton::Left;
    let point = |x| slint::LogicalPosition::new(x, 541.);
    let movement = |x| {
        ui.window()
            .dispatch_event(WindowEvent::PointerMoved { position: point(x) })
    };
    let down = |x| {
        movement(x);
        ui.window().dispatch_event(WindowEvent::PointerPressed {
            position: point(x),
            button,
        });
    };
    let release = |x| {
        ui.window().dispatch_event(WindowEvent::PointerReleased {
            position: point(x),
            button,
        })
    };
    let set = |level| Command::SetMore(MoreChange::Volume(level));

    down(858.);
    movement(980.);
    movement(782.);
    assert_eq!(ui.get_editing_more(), MoreKey::None);
    assert_eq!(ui.get_more_data().volume, 6);
    assert!(sent.try_recv().is_err(), "dragging previews locally");
    snapshot(ui, "more-volume");
    release(782.);
    assert_eq!(sent.try_recv().unwrap(), set(4));
    assert!(sent.try_recv().is_err(), "one command per release");

    down(713.);
    movement(858.);
    release(858.);
    down(710.);
    movement(930.);
    press(ui, Key::Escape);
    release(930.);
    assert!(
        sent.try_recv().is_err(),
        "unchanged and cancelled drags do not commit"
    );
    click(ui, 675., 541.);
    assert_eq!(sent.try_recv().unwrap(), set(1));
    click(ui, 1006., 541.);
    assert_eq!(sent.try_recv().unwrap(), set(10));
    assert!(sent.try_recv().is_err());
    press(ui, Key::LeftArrow);
    assert_eq!(sent.try_recv().unwrap(), set(5));
    assert!(sent.try_recv().is_err());
}

fn exercise_find(
    ui: &MainWindow,
    sender: &watch::Sender<State>,
    sent: &mut mpsc::Receiver<Command>,
) {
    use buds_session::{FindStatus, FindTarget};
    let settle =
        || i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(250));
    let read_warning =
        || i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(1350));
    let next = || click(ui, 640., 443.);
    let update = |find, left, right| {
        sender.send_modify(|state| {
            state.find = find;
            state.placement.left = left;
            state.placement.right = right;
        });
        ui.invoke_sync_state();
        settle();
    };
    let worn = Some(EarPosition::InEar);
    let out = Some(EarPosition::Out);
    let original = sender.borrow().placement;
    update(FindStatus::Idle, worn, worn);
    click(ui, 858., 249.);
    settle();
    assert!(ui.get_find_open());
    assert_eq!(sent.try_recv().unwrap(), Command::CheckFind);
    update(FindStatus::Idle, worn, worn);
    assert!(ui.get_find_available());
    read_warning();
    snapshot(ui, "find-worn");
    dark_snapshot(ui, "find-worn-dark");
    let size = ui.window().size();
    ui.window().set_size(PhysicalSize::new(766, 554));
    settle();
    assert!(ui.get_find_open() && ui.get_left().in_ear && ui.get_right().in_ear);
    snapshot(ui, "find-small");
    ui.window().set_size(size);
    settle();
    next();
    settle();
    next();
    assert!(
        sent.try_recv().is_err(),
        "double click cannot skip warning 2"
    );
    read_warning();
    snapshot(ui, "find-distance");
    next();
    settle();
    next();
    assert!(sent.try_recv().is_err(), "cannot skip the last warning");
    read_warning();
    snapshot(ui, "find-confirm");

    // Changing one sensor in the last step must restart the whole flow.
    update(FindStatus::Idle, out, worn);
    for _ in 0..2 {
        read_warning();
        next();
        settle();
        assert!(sent.try_recv().is_err());
    }
    // The other side now reports wear. Cancel before the final step.
    update(FindStatus::Idle, worn, out);
    read_warning();
    assert!(ui.get_left().in_ear && !ui.get_right().in_ear);
    snapshot(ui, "find-single");
    next();
    settle();
    assert!(sent.try_recv().is_err());
    press(ui, slint::platform::Key::Escape);
    settle();
    assert!(!ui.get_find_open());
    click(ui, 858., 249.);
    settle();
    assert_eq!(sent.try_recv().unwrap(), Command::CheckFind);
    update(FindStatus::Idle, worn, out);
    for _ in 0..2 {
        read_warning();
        next();
        settle();
        assert!(sent.try_recv().is_err());
    }
    read_warning();
    next();
    assert_eq!(
        sent.try_recv().unwrap(),
        Command::StartFind(FindTarget::LeftWorn)
    );
    update(FindStatus::Ringing, worn, out);
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_secs(30));
    assert!(sent.try_recv().is_err(), "no automatic stop");
    snapshot(ui, "find-ringing");
    click(ui, 532., 443.);
    assert_eq!(sent.try_recv().unwrap(), Command::StopFind);
    update(FindStatus::Stopped, worn, out);
    next();
    assert_eq!(sent.try_recv().unwrap(), Command::CheckFind);
    for left in [None, Some(EarPosition::InCase)] {
        update(FindStatus::Blocked, left, out);
        assert!(!ui.get_find_available());
        assert_eq!(ui.get_find_phase(), FindPhase::Blocked);
        if left == Some(EarPosition::InCase) {
            snapshot(ui, "find-case");
        }
        next();
        assert_eq!(sent.try_recv().unwrap(), Command::CheckFind);
        assert!(sent.try_recv().is_err());
    }
    update(FindStatus::Blocked, out, out);
    assert!(
        sent.try_recv().is_err(),
        "taking the buds off must never start the tone"
    );
    next();
    assert_eq!(sent.try_recv().unwrap(), Command::CheckFind);
    update(FindStatus::Idle, out, out);
    assert!(ui.get_find_available());
    next();
    assert!(sent.try_recv().is_err(), "premature click cannot play");
    read_warning();
    snapshot(ui, "find-ready");
    next();
    assert_eq!(
        sent.try_recv().unwrap(),
        Command::StartFind(FindTarget::Out)
    );
    update(FindStatus::Idle, out, out);
    assert_eq!(ui.get_find_phase(), FindPhase::Starting);
    // A late session notification must always make the stop control available.
    ui.set_find_open(false);
    settle();
    update(FindStatus::Ringing, out, out);
    assert!(ui.get_find_open());
    press(ui, slint::platform::Key::Escape);
    assert_eq!(sent.try_recv().unwrap(), Command::StopFind);
    assert!(ui.get_find_open());
    update(FindStatus::Unconfirmed, out, out);
    assert_eq!(ui.get_find_phase(), FindPhase::Unconfirmed);
    snapshot(ui, "find-unconfirmed");
    click(ui, 532., 443.);
    assert_eq!(sent.try_recv().unwrap(), Command::StopFind);
    update(FindStatus::Stopped, out, out);
    assert_eq!(ui.get_find_phase(), FindPhase::Stopped);
    snapshot(ui, "find-stopped");
    click(ui, 424., 443.);
    settle();
    assert!(!ui.get_find_open());
    assert!(sent.try_recv().is_err());

    // Losing the link while ringing cannot count as a confirmed stop.
    update(FindStatus::Ringing, out, out);
    sender.send_modify(|state| {
        state.phase = Phase::Error;
        state.find = FindStatus::Idle;
    });
    ui.invoke_sync_state();
    settle();
    assert!(ui.get_find_open() && !ui.get_find_available());
    assert_eq!(ui.get_find_phase(), FindPhase::Lost);
    snapshot(ui, "find-lost");
    click(ui, 532., 443.);
    settle();
    assert!(!ui.get_find_open());
    assert!(sent.try_recv().is_err());
    sender.send_modify(|state| state.phase = Phase::Connected);
    update(FindStatus::Idle, original.left, original.right);
    assert_eq!(sent.try_recv().unwrap(), Command::ReadMore);
    assert!(sent.try_recv().is_err());
}

#[test]
fn desktop_flow_and_snapshots() {
    use buds_session::{Feature, MoreChange, MoreStatus};
    slint::platform::set_platform(Box::new(TestingBackend::new(TestingBackendOptions {
        mock_time: true,
        threading: false,
        renderer_name: Some("software".into()),
    })))
    .unwrap();
    let ui = MainWindow::new().unwrap();
    // Simulate the interval between finding a matching catalogue picture
    // and receiving a cloud photo. Never keep it for a different variant.
    let mut paired = presenter::example(0);
    paired.phase = Phase::Idle;
    product_art::render(&ui, &paired, paired.devices.first());
    ui.set_art_style(ArtStyle::Pair);
    paired.phase = Phase::Connected;
    product_art::render(&ui, &paired, paired.devices.first());
    assert_eq!(ui.get_art_style(), ArtStyle::Pair);
    paired.product_id = Some(0x068c10);
    paired.color_id = Some(4);
    product_art::render(&ui, &paired, paired.devices.first());
    assert_eq!(ui.get_art_style(), ArtStyle::Fallback);
    paired.product_id = Some(0x061410);
    product_art::render(&ui, &paired, paired.devices.first());
    ui.set_art_style(ArtStyle::Earbuds);
    paired.color_id = Some(2);
    product_art::render(&ui, &paired, paired.devices.first());
    assert_eq!(ui.get_art_style(), ArtStyle::Fallback);
    product_art::install_test_cache(&ui);
    let (commands, mut sent) = mpsc::channel(8);
    let (sender, live) = watch::channel(State::default());
    let app = Rc::new(App {
        window: ui.as_weak(),
        tray: None,
        selection: Default::default(),
        prefs: Default::default(),
        commands,
        live,
    });
    app.bind(&ui);
    app.redraw();
    ui.show().unwrap();
    ui.window().set_size(PhysicalSize::new(1064, 606));
    assert_eq!(ui.get_left().level, -1);
    snapshot(&ui, "disconnected");
    let mut waiting = State {
        waiting_for: Some(2),
        devices: presenter::example(0).devices,
        ..State::default()
    };
    ui.set_last_device("我的耳机".into());
    sender.send(waiting.clone()).unwrap();
    ui.invoke_sync_state();
    assert_eq!(ui.get_headline(), "我的耳机");
    assert!(
        !ui.get_has_device(),
        "a different paired headset is not the target"
    );
    waiting.devices.push(buds_session::Device {
        address: 2,
        name: "OPPO Enco Free4（丹拿版）".into(),
        connected: false,
    });
    sender.send(waiting).unwrap();
    ui.invoke_sync_state();
    assert_eq!(ui.get_status(), "等待连接");
    assert!(ui.get_has_device() && !ui.get_scanning());
    assert_eq!(ui.get_headline(), "OPPO Enco Free4（丹拿版）");
    snapshot(&ui, "waiting");
    assert!(sent.try_recv().is_err());
    ui.set_last_device("".into());
    sender.send(State::default()).unwrap();
    ui.invoke_sync_state();
    // The sidebar only changes local view state while disconnected.
    assert_eq!(ui.get_page(), Page::Overview);
    press(&ui, slint::platform::Key::Tab);
    press(&ui, slint::platform::Key::Tab);
    press(&ui, slint::platform::Key::Return);
    assert_eq!(ui.get_page(), Page::Noise);
    click(&ui, 330., 470.);
    click(&ui, 81., 254.);
    assert_eq!(ui.get_page(), Page::Sound);
    assert_eq!(ui.get_eq_name(), "未连接");
    click(&ui, 972., 371.);
    click(&ui, 81., 304.);
    assert_eq!(ui.get_gesture_status(), "未连接");
    click(&ui, 972., 371.);
    click(&ui, 81., 354.);
    assert_eq!(ui.get_page(), Page::More);
    assert!(!ui.get_more_status().is_empty());
    click(&ui, 972., 248.);
    assert!(sent.try_recv().is_err());
    click(&ui, 87., 104.);
    assert_eq!(ui.get_page(), Page::Overview);
    click(&ui, 83., 520.);
    assert!(ui.get_about());
    click(&ui, 86., 254.);
    assert_eq!(ui.get_page(), Page::Overview);
    assert!(!ui.get_about());
    click(&ui, 83., 520.);
    snapshot(&ui, "credits");
    dark_snapshot(&ui, "credits-dark");
    press(&ui, slint::platform::Key::Escape);
    assert!(!ui.get_about());
    click(&ui, 729., 30.);
    assert!(!ui.get_connected() && !ui.get_picker());
    assert!(sent.try_recv().is_err(), "blank title space has no action");

    // Feed fixtures through the same session channel as real readbacks.
    sender.send(presenter::example(0)).unwrap();
    ui.invoke_sync_state();
    assert!(ui.get_connected());
    assert_eq!(ui.get_left().level, 86);
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(400));
    snapshot(&ui, "connected");
    exercise_settings(&ui);
    exercise_panel(&ui, &mut sent);
    assert!(
        sent.try_recv().is_err(),
        "settings must not send device commands"
    );
    ui.set_system_animations(true);
    exercise_model(&ui);
    assert!(sent.try_recv().is_err(), "rotation is local to the viewer");
    // Overview shortcuts use the same command callbacks as the full panels.
    let mut choose_audio = |x, y, expected| {
        click(&ui, x, y);
        assert_eq!(sent.try_recv().unwrap(), expected);
        sender.send_modify(|state| match expected {
            Command::SetAnc(mode) => state.anc = AncStatus::Ready(mode),
            Command::SetEq(slot) => state.eq = EqStatus::Ready(slot),
            _ => unreachable!(),
        });
        ui.invoke_sync_state();
    };
    choose_audio(469., 548., Command::SetAnc(AncMode::Transparency));
    assert_eq!(ui.get_anc_mode(), AncMode::Transparency as i32);
    choose_audio(276., 548., Command::SetAnc(AncMode::Deep));
    assert_eq!(ui.get_anc_mode(), AncMode::Deep as i32);
    click(&ui, 276., 548.);
    snapshot(&ui, "quick-levels");
    choose_audio(370., 548., Command::SetAnc(AncMode::Medium));
    assert_eq!(ui.get_anc_mode(), AncMode::Medium as i32);
    choose_audio(828., 567., Command::SetEq(3));
    assert_eq!(ui.get_eq_slot(), 3);
    choose_audio(700., 529., Command::SetEq(0));
    assert_eq!(ui.get_eq_slot(), 0);
    assert_eq!(ui.get_page(), Page::Overview);
    click(&ui, 570., 492.);
    assert_eq!(ui.get_page(), Page::Noise);
    let settle =
        || i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(230));
    settle();
    for (x, y, mode) in [
        (505., 530., AncMode::Light),
        (655., 530., AncMode::Medium),
        (945., 530., AncMode::Smart),
        (520., 438., AncMode::Adaptive),
        (728., 438., AncMode::Transparency),
        (933., 438., AncMode::Off),
        (315., 438., AncMode::Smart),
        (803., 530., AncMode::Deep),
    ] {
        choose_audio(x, y, Command::SetAnc(mode));
        settle();
        assert_eq!(ui.get_anc_mode(), mode as i32);
    }
    assert!(sent.try_recv().is_err());
    for (y, page, name) in [
        (204., Page::Noise, "noise"),
        (254., Page::Sound, "sound"),
        (304., Page::Gestures, "gestures"),
    ] {
        click(&ui, 81., y);
        assert_eq!(ui.get_page(), page);
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(220));
        snapshot(&ui, name);
    }
    assert_eq!(sent.try_recv().unwrap(), Command::ReadGestures);
    click(&ui, 730., 463.);
    settle();
    assert!(ui.get_editing_gesture());
    click(&ui, 532., 327.);
    click(&ui, 620., 387.);
    settle();
    let change = buds_session::GestureChange::Binding {
        side: 2,
        group: 1,
        action: 1,
        function: 1,
    };
    assert_eq!(sent.try_recv().unwrap(), Command::SetGesture(change));
    sender.send_modify(|state| {
        let map = change.apply(state.gestures.confirmed().unwrap()).unwrap();
        state.gestures = buds_session::GestureStatus::Ready(map);
    });
    ui.invoke_sync_state();
    assert_eq!(
        ui.get_gesture_normal().row_data(0).unwrap().right,
        "播放 / 暂停"
    );
    assert_eq!(ui.get_gesture_normal().row_data(0).unwrap().left, "未设置");
    assert!(sent.try_recv().is_err());
    click(&ui, 81., 354.);
    settle();
    assert_eq!(sent.try_recv().unwrap(), Command::ReadMore);
    click(&ui, 978., 364.);
    assert_eq!(
        sent.try_recv().unwrap(),
        Command::SetMore(MoreChange::Switch(Feature::Game, true))
    );
    sender.send_modify(|state| state.more.game = Some(true));
    ui.invoke_sync_state();
    settle();
    assert_eq!(ui.get_more_data().game, 1);
    click(&ui, 675., 541.);
    assert_eq!(
        sent.try_recv().unwrap(),
        Command::SetMore(MoreChange::Volume(1))
    );
    sender.send_modify(|state| state.more.volume = Some(1));
    ui.invoke_sync_state();
    assert_eq!(ui.get_more_data().volume, 1);
    assert_eq!(ui.get_editing_more(), MoreKey::None);
    click(&ui, 565., 318.);
    settle();
    assert_eq!(ui.get_editing_more(), MoreKey::Dual);
    click(&ui, 622., 364.);
    assert_eq!(
        sent.try_recv().unwrap(),
        Command::SetMore(MoreChange::Switch(Feature::Dual, false))
    );
    sender.send_modify(|state| {
        state.more.dual = Some(false);
        state.more.devices.as_mut().unwrap().retain(|d| d.local);
    });
    ui.invoke_sync_state();
    settle();
    assert_eq!(ui.get_more_data().dual, 0);
    assert_eq!(ui.get_more_data().peers.row_count(), 1);
    click(&ui, 858., 249.);
    assert_eq!(sent.try_recv().unwrap(), Command::CheckFind);
    ui.invoke_sync_state();
    settle();
    assert!(ui.get_find_open());
    assert_eq!(ui.get_find_phase(), FindPhase::Idle);
    assert!(ui.get_find_available());
    for _ in 0..3 {
        assert_eq!(ui.get_find_phase(), FindPhase::Idle);
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(1350));
        click(&ui, 640., 443.);
        settle();
    }
    assert_eq!(
        sent.try_recv().unwrap(),
        Command::StartFind(buds_session::FindTarget::BothWorn)
    );
    sender.send_modify(|state| state.find = buds_session::FindStatus::Ringing);
    ui.invoke_sync_state();
    assert_eq!(ui.get_find_phase(), FindPhase::Ringing);
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_secs(60));
    assert_eq!(ui.get_find_phase(), FindPhase::Ringing);
    click(&ui, 532., 443.);
    assert_eq!(sent.try_recv().unwrap(), Command::StopFind);
    sender.send_modify(|state| state.find = buds_session::FindStatus::Stopped);
    ui.invoke_sync_state();
    settle();
    assert_eq!(ui.get_find_phase(), FindPhase::Stopped);
    click(&ui, 424., 443.);
    settle();
    assert!(!ui.get_find_open());
    assert!(sent.try_recv().is_err());
    click(&ui, 81., 304.);
    settle();
    assert_eq!(sent.try_recv().unwrap(), Command::ReadGestures);
    click(&ui, 80., 568.);
    assert!(ui.get_collapsed());
    assert_eq!(ui.get_page(), Page::Gestures);
    click(&ui, 36., 104.);
    assert_eq!(ui.get_page(), Page::Overview);
    assert!(ui.get_connected());
    assert_eq!(ui.get_left().level, 86);
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(400));
    snapshot(&ui, "collapsed");
    click(&ui, 36., 568.);
    assert!(!ui.get_collapsed());
    ui.window().set_size(PhysicalSize::new(1440, 900));
    snapshot(&ui, "wide");
    ui.window().set_size(PhysicalSize::new(1920, 1032));
    snapshot(&ui, "overview-max");
    ui.window().set_size(PhysicalSize::new(766, 554));
    snapshot(&ui, "small");
    click(&ui, 36., 254.);
    assert_eq!(ui.get_page(), Page::Sound);
    assert!(!ui.get_collapsed(), "narrow mode must preserve preferences");
    click(&ui, 36., 104.);
    ui.window().set_size(PhysicalSize::new(1064, 606));
    for (page, level, name) in [(1, -1, "unknown"), (2, 14, "low")] {
        click(&ui, 976., 305.);
        assert_eq!(sent.try_recv().unwrap(), Command::Refresh);
        assert_eq!(sent.try_recv().unwrap(), Command::ReadAnc);
        assert_eq!(sent.try_recv().unwrap(), Command::ReadEq);
        sender.send(presenter::example(page)).unwrap();
        ui.invoke_sync_state();
        assert_eq!(ui.get_case_level().level, level);
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(400));
        snapshot(&ui, name);
    }
    click(&ui, 294., 221.);
    assert_eq!(sent.try_recv().unwrap(), Command::Disconnect);
    sender
        .send(State {
            devices: presenter::example(0).devices,
            ..Default::default()
        })
        .unwrap();
    ui.invoke_sync_state();
    assert!(!ui.get_connected());
    // Wait for the paired-device action to reach its final position.
    settle();
    click(&ui, 294., 272.);
    assert_eq!(sent.try_recv().unwrap(), Command::Connect(1));
    sender.send(presenter::example(0)).unwrap();
    ui.invoke_sync_state();
    assert!(ui.get_connected());
    assert!(sent.try_recv().is_err());

    let mut state = State::default();
    state.devices.push(buds_session::Device {
        name: "My headphones".into(),
        address: 18,
        connected: true,
    });
    sender.send(state).unwrap();
    ui.invoke_sync_state();
    assert_eq!(ui.get_devices().row_count(), 0);
    click(&ui, 844., 30.);
    assert!(ui.get_picker());
    settle();
    click(&ui, 382., 464.);
    assert_eq!(ui.get_devices().row_count(), 1);
    assert!(
        !ui.get_has_device(),
        "unrelated devices require explicit selection"
    );
    assert!(ui.get_picker());
    ui.window().set_size(PhysicalSize::new(766, 554));
    snapshot(&ui, "picker");
    dark_snapshot(&ui, "picker-dark");
    press(&ui, slint::platform::Key::Escape);
    assert!(!ui.get_picker());
    click(&ui, 546., 30.);
    assert!(ui.get_picker());
    click(&ui, 300., 200.);
    assert!(!ui.get_picker());

    assert_eq!(sent.try_recv().unwrap(), Command::Connect(18));
    sender.send_modify(|state| {
        state.active = Some(18);
        state.phase = Phase::Connecting;
        state.detail = "正在连接耳机".into();
    });
    ui.invoke_sync_state();
    assert!(ui.get_connecting() && !ui.get_connected());
    settle();
    click(&ui, 170., 252.);
    assert_eq!(sent.try_recv().unwrap(), Command::Disconnect);
    sender.send_modify(|state| {
        state.phase = Phase::Connected;
        state.updated = Some(std::time::SystemTime::now());
        state.battery.left = Some(buds_session::Level {
            percent: 100,
            charging: true,
        });
    });
    ui.invoke_sync_state();
    assert!(ui.get_connected());
    assert_eq!(sent.try_recv().unwrap(), Command::ReadAnc);
    assert_eq!(sent.try_recv().unwrap(), Command::ReadEq);
    assert_eq!(ui.get_subtitle(), "00:00:00:00:00:12");
    assert_eq!(ui.get_left().level, 100);
    assert!(ui.get_left().charging);
    assert_eq!(ui.get_left().status, "充电中");
    assert_eq!(ui.get_right().level, -1);
    // Replay an open Enco Free4 with both buds at 100%. The case changes
    // from 0x3c to 0xbc on USB power without its percentage changing.
    sender.send_modify(|state| {
        state.devices[0].name = "OPPO Enco Free4（丹拿版）".into();
        state.product_id = Some(0x06c010);
        state.color_id = Some(3);
        state.placement = buds_session::Placement {
            left: Some(EarPosition::InCase),
            right: Some(EarPosition::InCase),
            lid_open: Some(true),
        };
        let full = Some(buds_session::Level {
            percent: 100,
            charging: false,
        });
        state.battery = buds_session::Battery {
            left: full,
            right: full,
            case: Some(buds_session::Level {
                percent: 60,
                charging: false,
            }),
        };
    });
    ui.invoke_sync_state();
    assert_eq!(ui.get_left().status, "在盒已满");
    assert_eq!(ui.get_right().status, "在盒已满");
    assert!(!ui.get_left().charging && !ui.get_right().charging);
    assert_eq!(ui.get_case_level().status, "已开盖");
    sender.send_modify(|state| {
        state.placement.left = Some(EarPosition::Out);
        state.battery.case.as_mut().unwrap().charging = true;
    });
    ui.invoke_sync_state();
    assert_eq!(ui.get_left().status, "已取出");
    assert_eq!(ui.get_case_level().level, 60);
    assert!(ui.get_case_level().charging);
    assert_eq!(ui.get_case_level().status, "充电中");
    sender.send_modify(|state| state.placement.left = Some(EarPosition::InCase));
    ui.invoke_sync_state();
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(400));
    snapshot(&ui, "charging-small");
    ui.window().set_size(PhysicalSize::new(1064, 606));
    snapshot(&ui, "charging");
    let before_wear = sender.borrow().clone();
    sender.send_modify(|state| {
        state.placement.left = Some(EarPosition::InEar);
        state.placement.right = Some(EarPosition::InEar);
        state.battery.case = None;
    });
    ui.invoke_sync_state();
    assert!(ui.get_left().in_ear && ui.get_right().in_ear);
    assert_eq!(ui.get_left().status, "已入耳");
    assert_eq!(ui.get_right().status, "已入耳");
    assert_eq!(ui.get_case_level().level, -1);
    assert_eq!(ui.get_case_level().status, "已开盖");
    snapshot(&ui, "wearing");
    click(&ui, 469., 548.);
    click(&ui, 828., 567.);
    assert!(sent.try_recv().is_err(), "unverified controls are disabled");
    click(&ui, 81., 204.);
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(20));
    assert_eq!(sent.try_recv().unwrap(), Command::ReadAnc);
    click(&ui, 624., 465.);
    assert!(sent.try_recv().is_err(), "no writes before a verified read");
    // Another device's last strength never becomes this device's preference.
    sender.send_modify(|state| state.anc = AncStatus::Ready(AncMode::Transparency));
    ui.invoke_sync_state();
    settle();
    assert_eq!(ui.get_anc_strength(), 0);
    snapshot(&ui, "anc-ambient");
    click(&ui, 315., 438.);
    settle();
    assert!(
        sent.try_recv().is_err(),
        "let the user pick the first strength"
    );
    assert_eq!(ui.get_anc_mode(), AncMode::Transparency as i32);
    click(&ui, 315., 438.);
    settle();
    click(&ui, 730., 530.);
    assert!(
        sent.try_recv().is_err(),
        "collapsed levels cannot be clicked"
    );
    click(&ui, 315., 438.);
    settle();
    click(&ui, 803., 530.);
    assert_eq!(sent.try_recv().unwrap(), Command::SetAnc(AncMode::Deep));
    sender.send_modify(|state| state.anc = AncStatus::Ready(AncMode::Deep));
    ui.invoke_sync_state();
    settle();
    snapshot(&ui, "anc");
    dark_snapshot(&ui, "anc-dark");
    click(&ui, 315., 438.);
    click(&ui, 803., 530.);
    assert!(sent.try_recv().is_err(), "current selection is a no-op");
    click(&ui, 655., 530.);
    assert_eq!(sent.try_recv().unwrap(), Command::SetAnc(AncMode::Medium));
    assert_eq!(ui.get_anc_mode(), AncMode::Deep as i32);
    sender.send_modify(|state| state.anc = AncStatus::Applying(AncMode::Medium));
    ui.invoke_sync_state();
    assert!(ui.get_anc_busy());
    assert_eq!(ui.get_anc_mode(), AncMode::Deep as i32);
    assert_eq!(ui.get_anc_strength(), AncMode::Deep as i32);
    click(&ui, 728., 438.);
    click(&ui, 945., 530.);
    assert!(sent.try_recv().is_err());
    sender.send_modify(|state| state.anc = AncStatus::Mismatch(AncMode::Deep));
    ui.invoke_sync_state();
    assert!(ui.get_anc_warning());
    assert_eq!(ui.get_anc_mode(), AncMode::Deep as i32);
    sender.send_modify(|state| state.anc = AncStatus::Ready(AncMode::Adaptive));
    ui.invoke_sync_state();
    settle();
    assert_eq!(ui.get_anc_strength(), AncMode::Deep as i32);
    click(&ui, 315., 438.);
    assert_eq!(sent.try_recv().unwrap(), Command::SetAnc(AncMode::Deep));
    sender.send_modify(|state| state.anc = AncStatus::Ready(AncMode::Deep));
    ui.invoke_sync_state();
    settle();
    click(&ui, 967., 375.);
    assert_eq!(sent.try_recv().unwrap(), Command::ReadAnc);
    sender.send_modify(|state| state.anc = AncStatus::Ready(AncMode::Medium));
    ui.invoke_sync_state();
    assert_eq!(ui.get_anc_mode(), AncMode::Medium as i32);
    ui.window().set_size(PhysicalSize::new(766, 554));
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(200));
    snapshot(&ui, "anc-small");
    click(&ui, 330., 402.);
    assert_eq!(sent.try_recv().unwrap(), Command::SetAnc(AncMode::Adaptive));
    sender.send_modify(|state| state.anc = AncStatus::Ready(AncMode::Adaptive));
    ui.invoke_sync_state();
    settle();
    click(&ui, 165., 402.);
    assert_eq!(sent.try_recv().unwrap(), Command::SetAnc(AncMode::Medium));
    click(&ui, 36., 254.);
    settle();
    assert_eq!(sent.try_recv().unwrap(), Command::ReadEq);
    sender.send_modify(|state| state.eq = EqStatus::Reading);
    ui.invoke_sync_state();
    assert!(ui.get_eq_busy());
    click(&ui, 685., 342.);
    assert!(sent.try_recv().is_err());
    let profile = |id| {
        buds_session::EqProfile::for_product(id)
            .unwrap()
            .with_firmware(Some(138))
    };
    sender.send_modify(|state| {
        state.eq_profile = profile(0x06c010);
        state.eq = EqStatus::Ready(0);
    });
    ui.invoke_sync_state();
    assert_eq!(ui.get_eq_name(), "至臻原音");
    assert!(ui.get_eq_ready() && !ui.get_eq_busy());
    assert_eq!(ui.get_eq_options().row_count(), 6);
    settle();
    snapshot(&ui, "eq-small");
    click(&ui, 529., 474.);
    assert_eq!(sent.try_recv().unwrap(), Command::SetEq(3));
    sender.send_modify(|state| state.eq = EqStatus::Applying(3));
    ui.invoke_sync_state();
    assert!(ui.get_eq_busy());
    assert_eq!(ui.get_eq_slot(), 0);
    click(&ui, 678., 474.);
    assert!(sent.try_recv().is_err());
    sender.send_modify(|state| state.eq = EqStatus::Ready(3));
    ui.invoke_sync_state();
    assert_eq!(ui.get_eq_name(), "丹拿特调");
    ui.window().set_size(PhysicalSize::new(1064, 606));
    settle();
    snapshot(&ui, "eq");
    dark_snapshot(&ui, "eq-dark");
    click(&ui, 758., 522.);
    assert!(sent.try_recv().is_err(), "selected preset is a no-op");
    click(&ui, 940., 522.);
    assert_eq!(sent.try_recv().unwrap(), Command::SetEq(8));
    sender.send_modify(|state| state.eq = EqStatus::Mismatch(3));
    ui.invoke_sync_state();
    assert!(ui.get_eq_warning());
    assert_eq!(ui.get_eq_slot(), 3);
    click(&ui, 971., 372.);
    assert_eq!(sent.try_recv().unwrap(), Command::ReadEq);
    for (id, name) in [
        (1, "纯享人声"),
        (2, "澎湃低音"),
        (3, "丹拿特调"),
        (7, "活力动感"),
        (8, "丹拿人声"),
        (4, "预设 0x04"),
    ] {
        sender.send_modify(|state| state.eq = EqStatus::Ready(id));
        ui.invoke_sync_state();
        assert_eq!(ui.get_eq_name(), name);
    }
    assert_eq!(ui.get_anc_mode(), AncMode::Adaptive as i32);
    // Leave the misleading Bluetooth display name in place. Only the verified ID counts.
    sender.send_modify(|state| {
        state.eq_profile = profile(0x068c10);
        state.product_id = Some(0x068c10);
        state.color_id = Some(1);
        state.eq = EqStatus::Ready(3);
    });
    ui.invoke_sync_state();
    assert_eq!(ui.get_eq_name(), "预设 0x03");
    assert_eq!(ui.get_art_model(), "OPPO Enco Free4 水漾蓝");
    sender.send_modify(|state| state.color_id = Some(4));
    ui.invoke_sync_state();
    assert_eq!(ui.get_art_model(), "OPPO Enco Free4 珠光白");
    assert_eq!(
        ui.get_eq_options()
            .iter()
            .map(|p| p.slot)
            .collect::<Vec<_>>(),
        [0, 1, 2, 7]
    );
    sender.send_modify(|state| {
        state.devices[0].name = "OPPO Enco Free4".into();
        state.eq = EqStatus::Ready(0);
    });
    ui.invoke_sync_state();
    settle();
    snapshot(&ui, "eq-standard");
    click(&ui, 895., 520.);
    assert_eq!(sent.try_recv().unwrap(), Command::SetEq(7));
    sender.send_modify(|state| {
        state.devices[0].name = "OPPO Enco Free4（丹拿版）".into();
        state.product_id = Some(0x06c010);
        state.color_id = Some(3);
        state.eq_profile = Default::default();
        state.eq = EqStatus::Unsupported;
    });
    ui.invoke_sync_state();
    assert_eq!(ui.get_eq_options().row_count(), 0);
    sender.send_modify(|state| state.eq = EqStatus::Failed);
    ui.invoke_sync_state();
    assert!(ui.get_eq_warning() && !ui.get_eq_ready());
    assert_eq!(ui.get_eq_name(), "读取失败");
    click(&ui, 81., 104.);
    settle();
    assert!(
        sent.try_recv().is_err(),
        "switching pages does not retry a failed query"
    );
    sender.send_modify(|state| {
        state.eq_profile = profile(0x06c010);
        state.eq = EqStatus::Ready(0);
    });
    ui.invoke_sync_state();
    settle();
    snapshot(&ui, "overview-live");
    dark_snapshot(&ui, "overview-live-dark");
    click(&ui, 469., 548.);
    assert_eq!(
        sent.try_recv().unwrap(),
        Command::SetAnc(AncMode::Transparency)
    );
    click(&ui, 828., 567.);
    assert_eq!(sent.try_recv().unwrap(), Command::SetEq(3));
    assert_eq!(ui.get_eq_slot(), 0);
    assert_eq!(ui.get_anc_mode(), AncMode::Adaptive as i32);
    sender.send_modify(|state| {
        state.anc = AncStatus::Applying(AncMode::Transparency);
        state.eq = EqStatus::Applying(3);
    });
    ui.invoke_sync_state();
    click(&ui, 558., 548.);
    click(&ui, 950., 567.);
    assert!(sent.try_recv().is_err());
    sender.send_modify(|state| {
        state.anc = AncStatus::Ready(AncMode::Transparency);
        state.eq = EqStatus::Ready(3);
    });
    ui.invoke_sync_state();
    assert_eq!(ui.get_eq_slot(), 3);
    assert_eq!(ui.get_anc_mode(), AncMode::Transparency as i32);
    click(&ui, 976., 305.);
    assert_eq!(sent.try_recv().unwrap(), Command::Refresh);
    assert_eq!(sent.try_recv().unwrap(), Command::ReadAnc);
    assert_eq!(sent.try_recv().unwrap(), Command::ReadEq);
    sender.send_modify(|state| state.placement.right = Some(EarPosition::Out));
    ui.invoke_sync_state();
    assert!(ui.get_left().in_ear && !ui.get_right().in_ear);
    assert_eq!(ui.get_right().status, "已取出");
    snapshot(&ui, "single-ear");
    sender.send_modify(|state| {
        state.placement.right = Some(EarPosition::InEar);
        state.battery.right.as_mut().unwrap().charging = true;
    });
    ui.invoke_sync_state();
    assert!(ui.get_right().in_ear && !ui.get_right().charging);
    assert_eq!(ui.get_right().status, "已入耳");
    assert!(sent.try_recv().is_err());
    sender.send(before_wear).unwrap();
    ui.invoke_sync_state();
    ui.window().set_size(PhysicalSize::new(766, 554));
    sender.send_modify(|state| {
        state.battery.left.as_mut().unwrap().percent = 83;
        state.battery.case.as_mut().unwrap().charging = false;
    });
    ui.invoke_sync_state();
    assert_eq!(ui.get_left().status, "已入盒");
    assert!(!ui.get_left().charging && !ui.get_case_level().charging);
    assert_eq!(ui.get_case_level().status, "已开盖");
    sender.send_modify(|state| state.battery.left.as_mut().unwrap().percent = 100);
    ui.invoke_sync_state();
    click(&ui, 36., 304.);
    assert_eq!(ui.get_page(), Page::Gestures);
    settle();
    assert_eq!(sent.try_recv().unwrap(), Command::ReadGestures);
    sender.send_modify(|state| state.gestures = buds_session::GestureStatus::Reading);
    ui.invoke_sync_state();
    click(&ui, 690., 342.);
    assert!(sent.try_recv().is_err());
    sender.send_modify(|state| state.gestures = gestures::example());
    ui.invoke_sync_state();
    settle();
    assert_eq!(ui.get_gesture_normal().row_count(), 6);
    assert_eq!(ui.get_gesture_normal().row_data(1).unwrap().left, "下一首");
    assert_eq!(ui.get_gesture_normal().row_data(2).unwrap().right, "上一首");
    assert!(ui.get_gesture_hint().contains("降噪、通透"));
    assert_eq!(
        ui.get_gesture_calls().row_data(0).unwrap().right,
        "接听 / 挂断"
    );
    assert_eq!(ui.get_gesture_calls().row_data(2).unwrap().left, "拒接");
    snapshot(&ui, "gestures-small");
    ui.window().set_size(PhysicalSize::new(1064, 606));
    snapshot(&ui, "gestures-normal");
    click(&ui, 320., 498.);
    settle();
    assert!(ui.get_editing_gesture());
    snapshot(&ui, "gestures-editor");
    dark_snapshot(&ui, "gestures-editor-dark");
    press(&ui, slint::platform::Key::Escape);
    settle();
    assert!(!ui.get_editing_gesture());
    click(&ui, 300., 463.);
    settle();
    assert!(ui.get_editing_gesture());
    click(&ui, 620., 387.);
    assert!(ui.get_editing_gesture(), "unchanged selection stays open");
    click(&ui, 532., 327.);
    assert!(sent.try_recv().is_err(), "selecting alone cannot write");
    click(&ui, 620., 387.);
    settle();
    assert!(!ui.get_editing_gesture());
    assert_eq!(
        sent.try_recv().unwrap(),
        Command::SetGesture(buds_session::GestureChange::Binding {
            side: 1,
            group: 1,
            action: 1,
            function: 1,
        })
    );
    sender.send_modify(|state| {
        state.gestures = buds_session::GestureStatus::Applying(state.gestures.confirmed().unwrap())
    });
    ui.invoke_sync_state();
    click(&ui, 300., 463.);
    assert!(!ui.get_editing_gesture());
    assert_eq!(ui.get_gesture_normal().row_data(0).unwrap().left, "未设置");
    assert!(sent.try_recv().is_err());
    sender.send_modify(|state| state.gestures = gestures::example());
    ui.invoke_sync_state();
    click(&ui, 505., 463.);
    settle();
    assert!(ui.get_editing_gesture());
    snapshot(&ui, "gestures-cycle");
    click(&ui, 532., 235.);
    click(&ui, 532., 327.);
    click(&ui, 620., 433.);
    assert!(ui.get_editing_gesture(), "empty cycle must be blocked");
    assert!(sent.try_recv().is_err());
    click(&ui, 532., 281.);
    click(&ui, 620., 433.);
    settle();
    assert_eq!(
        sent.try_recv().unwrap(),
        Command::SetGesture(buds_session::GestureChange::Cycle(0x800))
    );
    assert!(!ui.get_editing_gesture());
    click(&ui, 664., 371.);
    settle();
    snapshot(&ui, "gestures-calls");
    click(&ui, 337., 452.);
    settle();
    assert!(ui.get_editing_gesture());
    press(&ui, slint::platform::Key::Escape);
    settle();
    assert!(!ui.get_editing_gesture());
    assert!(
        sent.try_recv().is_err(),
        "viewing calls never changes the device"
    );
    click(&ui, 720., 535.);
    settle();
    assert!(ui.get_editing_gesture());
    click(&ui, 532., 281.);
    click(&ui, 620., 387.);
    settle();
    assert_eq!(
        sent.try_recv().unwrap(),
        Command::SetGesture(buds_session::GestureChange::Binding {
            side: 2,
            group: 6,
            action: 6,
            function: 0,
        })
    );
    click(&ui, 974., 371.);
    assert_eq!(sent.try_recv().unwrap(), Command::ReadGestures);
    sender.send_modify(|state| state.gestures = buds_session::GestureStatus::Failed);
    ui.invoke_sync_state();
    assert_eq!(ui.get_gesture_normal().row_count(), 0);
    assert_eq!(ui.get_gesture_calls().row_count(), 0);
    assert!(ui.get_gesture_warning());
    click(&ui, 81., 354.);
    settle();
    assert_eq!(sent.try_recv().unwrap(), Command::ReadMore);
    sender.send_modify(|state| {
        state.more = more::example();
        state.more_status = buds_session::MoreStatus::Ready;
    });
    ui.invoke_sync_state();
    settle();
    assert_eq!(ui.get_more_data().firmware, "138.138.105");
    assert!(ui.get_more_data().peers.row_data(0).unwrap().local);
    assert_eq!(ui.get_more_data().peers.row_count(), 2);
    snapshot(&ui, "more");
    dark_snapshot(&ui, "more-dark");
    exercise_find(&ui, &sender, &mut sent);
    click(&ui, 565., 318.);
    settle();
    assert_eq!(ui.get_editing_more(), MoreKey::Dual);
    snapshot(&ui, "more-dual");
    press(&ui, slint::platform::Key::Escape);
    settle();
    assert_eq!(ui.get_editing_more(), MoreKey::None);
    assert!(sent.try_recv().is_err());
    sender.send_modify(|state| state.placement.left = Some(EarPosition::InEar));
    ui.invoke_sync_state();
    assert!(ui.get_more_hint().contains("先摘下"));
    exercise_prompt_volume(&ui, &mut sent);
    sender.send_modify(|state| state.more_status = MoreStatus::Applying(MoreChange::Volume(4)));
    ui.invoke_sync_state();
    assert_eq!(ui.get_more_data().volume, 4);
    click(&ui, 675., 541.);
    assert!(sent.try_recv().is_err());
    sender.send_modify(|state| {
        state.more_status = MoreStatus::Mismatch;
        state.more.volume = Some(7);
    });
    ui.invoke_sync_state();
    assert_eq!(ui.get_more_data().volume, 7);
    assert!(ui.get_more_warning());
    sender.send_modify(|state| {
        state.placement.left = Some(EarPosition::InCase);
        state.more_status = MoreStatus::Ready;
        state.more.volume = Some(6);
    });
    ui.invoke_sync_state();
    assert!(!ui.get_more_hint().contains("先摘下"));
    click(&ui, 960., 480.);
    assert!(sent.try_recv().is_err(), "golden sound is read-only");
    for (y, feature, on) in [
        (309., Feature::SmartPause, false),
        (365., Feature::Game, true),
        (421., Feature::Spatial, true),
    ] {
        click(&ui, 978., y);
        assert_eq!(
            sent.try_recv().unwrap(),
            Command::SetMore(MoreChange::Switch(feature, on))
        );
    }
    sender.send_modify(|state| {
        state.more_status = MoreStatus::Applying(MoreChange::Switch(Feature::Game, true))
    });
    ui.invoke_sync_state();
    click(&ui, 978., 365.);
    assert_eq!(ui.get_more_data().game, 0);
    assert!(sent.try_recv().is_err());
    sender.send_modify(|state| state.more_status = MoreStatus::Ready);
    ui.invoke_sync_state();
    click(&ui, 965., 249.);
    assert_eq!(sent.try_recv().unwrap(), Command::ReadMore);
    ui.window().set_size(PhysicalSize::new(766, 554));
    settle();
    snapshot(&ui, "more-small");
    sender.send_modify(|state| {
        state.more.hi_res = Some(true);
        state.more.game = None;
        state.more.volume = None;
        state.more.devices = None;
    });
    ui.invoke_sync_state();
    assert_eq!(ui.get_more_data().game, -1);
    assert!(!ui.get_more_data().spatial_allowed);
    assert_eq!(ui.get_more_data().peers.row_count(), 0);
    click(&ui, 655., 384.);
    click(&ui, 648., 491.);
    assert_eq!(ui.get_editing_more(), MoreKey::None);
    assert!(sent.try_recv().is_err());
    click(&ui, 36., 104.);
    assert_eq!(ui.get_left().level, 100);
    assert!(ui.get_connected());
    settle();
    assert_eq!(sent.try_recv().unwrap(), Command::ReadAnc);
    assert_eq!(sent.try_recv().unwrap(), Command::ReadEq);
    click(&ui, 685., 255.);
    assert_eq!(sent.try_recv().unwrap(), Command::Refresh);
    sender.send_modify(|state| {
        state.phase = Phase::Error;
        state.active = None;
        state.battery = Default::default();
        state.detail = "读取电量超时，请确认耳机在线后重试".into();
        state.updated = None;
    });
    ui.invoke_sync_state();
    assert!(ui.get_failed() && !ui.get_connected());
    assert_eq!(ui.get_left().level, -1);
    assert!(ui.get_left().status.is_empty());
    assert!(ui.get_footer().contains("超时"));
    snapshot(&ui, "error");
    // The controls stay anchored to the right after a resize. Blank title
    // space handles a double click, while the caption buttons take one.
    assert!(!ui.window().is_maximized());
    click(&ui, 691., 30.);
    assert!(ui.window().is_maximized());
    snapshot(&ui, "maximized");
    click(&ui, 691., 30.);
    assert!(!ui.window().is_maximized());
    snapshot(&ui, "restored");
    ui.window().set_fullscreen(true);
    snapshot(&ui, "fullscreen");
    ui.window().set_fullscreen(false);
    tap(&ui, 300., 29.);
    assert!(!ui.window().is_maximized());
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(80));
    click(&ui, 300., 29.);
    assert!(ui.window().is_maximized());
    ui.window().set_maximized(false);
    click(&ui, 648., 30.);
    assert!(ui.window().is_minimized());
    ui.window().set_minimized(false);
    let closed = Rc::new(std::cell::Cell::new(false));
    let flag = closed.clone();
    ui.window().on_close_requested(move || {
        flag.set(true);
        slint::CloseRequestResponse::HideWindow
    });
    click(&ui, 734., 30.);
    assert!(closed.get());
    ui.hide().unwrap();
}
