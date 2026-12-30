//! On-demand 3D viewer. The download, GLB decoder and renderer do not share
//! a thread with Bluetooth, Slint or the independent static-photo loader.
mod renderer;
mod scene;

use super::{Client, MainWindow, Pixels, Request, Variant, cache_dir};
use glam::Vec2;
use renderer::Renderer;
use scene::Scene;
use slint::ComponentHandle;
use std::{
    f32::consts::{FRAC_PI_2, PI, TAU},
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, PartialEq, Debug)]
struct View {
    yaw: f32,
    pitch: f32,
}

impl Default for View {
    fn default() -> Self {
        Self {
            yaw: -24_f32.to_radians(),
            pitch: 18_f32.to_radians(),
        }
    }
}

impl View {
    const RAD_PER_PIXEL: f32 = 0.012;

    fn drag(&mut self, dx: f32, dy: f32) {
        if dx.is_finite() && dy.is_finite() {
            self.yaw = (self.yaw + dx * Self::RAD_PER_PIXEL) % TAU;
            self.pitch = (self.pitch + dy * Self::RAD_PER_PIXEL).clamp(-FRAC_PI_2, FRAC_PI_2);
        }
    }
}

const DURATION: Duration = Duration::from_millis(250);

#[derive(Clone, Copy)]
enum Movement {
    Coast(Vec2),
    Reset,
    Reveal,
}

#[derive(Clone, Copy)]
struct Animation {
    start: Instant,
    from: View,
    movement: Movement,
}

#[derive(Default)]
struct Orbit {
    view: View,
    enabled: bool,
    last: Option<Instant>,
    velocity: Vec2,
    animation: Option<Animation>,
}

impl Orbit {
    fn reveal(&mut self, now: Instant) {
        if self.enabled {
            self.view.yaw -= 15_f32.to_radians();
            self.animation = Some(Animation {
                start: now,
                from: self.view,
                movement: Movement::Reveal,
            });
        }
    }

    fn begin(&mut self, now: Instant) {
        self.animation = None;
        self.last = Some(now);
        self.velocity = Vec2::ZERO;
    }

    fn drag(&mut self, dx: f32, dy: f32, now: Instant) {
        if !dx.is_finite() || !dy.is_finite() {
            return;
        }
        self.animation = None;
        let before = self.view.pitch;
        self.view.drag(dx, dy);
        // Input timestamps come from Slint. Rendering may coalesce several
        // samples, but their relative timing still determines release speed.
        if let Some(last) = self.last.replace(now) {
            let dt = now.saturating_duration_since(last).as_secs_f32().max(0.001);
            let delta = Vec2::new(dx * View::RAD_PER_PIXEL, self.view.pitch - before);
            let weight = 1. - (-dt / 0.032).exp();
            self.velocity = self.velocity.lerp(delta / dt, weight);
        }
    }

    fn end(&mut self, now: Instant) {
        let Some(last) = self.last.take() else { return };
        // Holding the model still before releasing must leave it in place.
        let age = now.saturating_duration_since(last).as_secs_f32();
        let speed = (self.velocity * (1. - age / 0.075).max(0.)).clamp_length_max(5.5);
        if self.enabled && speed.length() > 0.2 {
            self.animation = Some(Animation {
                start: now,
                from: self.view,
                movement: Movement::Coast(speed),
            });
        }
    }

    fn reset(&mut self, now: Instant) {
        self.last = None;
        self.animation = None;
        if self.enabled && self.view != View::default() {
            self.animation = Some(Animation {
                start: now,
                from: self.view,
                movement: Movement::Reset,
            });
        } else {
            self.view = View::default();
        }
    }

    fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        if !enabled {
            self.last = None;
            if matches!(
                self.animation.map(|a| a.movement),
                Some(Movement::Reveal | Movement::Reset)
            ) {
                self.view = View::default();
            }
            self.animation = None;
        }
    }

    fn advance(&mut self, now: Instant) {
        let Some(Animation {
            start,
            from,
            movement,
        }) = self.animation
        else {
            return;
        };
        let duration = match movement {
            Movement::Reveal => Duration::from_millis(360),
            _ => DURATION,
        };
        let t =
            (now.saturating_duration_since(start).as_secs_f32() / duration.as_secs_f32()).min(1.);
        if t >= 1. {
            self.animation = None;
        }
        match movement {
            Movement::Coast(speed) => {
                // Integral of v(t) = v0 * (1-t)^2 over the elapsed interval.
                let delta = speed * (DURATION.as_secs_f32() / 3.) * (1. - (1. - t).powi(3));
                self.view.yaw = (from.yaw + delta.x) % TAU;
                self.view.pitch = (from.pitch + delta.y).clamp(-FRAC_PI_2, FRAC_PI_2);
            }
            Movement::Reset | Movement::Reveal => {
                let home = View::default();
                let yaw = (home.yaw - from.yaw + PI).rem_euclid(TAU) - PI;
                let ease = if matches!(movement, Movement::Reveal) {
                    1. - (1. - t).powi(3)
                } else {
                    t * t * (3. - 2. * t)
                };
                self.view.yaw = from.yaw + yaw * ease;
                self.view.pitch = from.pitch + (home.pitch - from.pitch) * ease;
                if t >= 1. {
                    self.view = home;
                }
            }
        }
    }
}

pub(super) enum Event {
    Select(Option<Variant>),
    Begin(Instant),
    Drag(f32, f32, Instant),
    End(Instant),
    Reset(Instant),
    Motion(bool),
}

fn present(ui: &MainWindow, id: Variant, frame: Option<Pixels>) {
    if Request::current(ui).variant != Some(id) {
        return;
    }
    if let Some(pixels) = frame {
        ui.set_model_image(slint::Image::from_rgba8_premultiplied(pixels));
        ui.set_model_ready(true);
    } else {
        ui.set_model_ready(false);
        ui.set_model_image(Default::default());
    }
}

fn viewer(ui: slint::Weak<MainWindow>, rx: mpsc::Receiver<Event>, enabled: bool) {
    let client = Client::new(cache_dir());
    let mut active = None;
    let mut renderer = None;
    let mut orbit = Orbit {
        enabled,
        ..Orbit::default()
    };
    let pending = Arc::new(Mutex::new(None));
    loop {
        let first = if orbit.animation.is_none() {
            let Ok(event) = rx.recv() else { break };
            Some(event)
        } else {
            None
        };
        let started = Instant::now();
        let before = orbit.view;
        let mut selected = false;
        // Apply every drag delta, but only draw the most recent orientation.
        for event in first.into_iter().chain(rx.try_iter()) {
            match event {
                Event::Select(id) => {
                    selected = true;
                    if active != id {
                        renderer = None;
                        active = id;
                        orbit = Orbit {
                            enabled: orbit.enabled,
                            ..Orbit::default()
                        };
                    }
                }
                Event::Begin(at) => orbit.begin(at),
                Event::Drag(dx, dy, at) => orbit.drag(dx, dy, at),
                Event::End(at) => orbit.end(at),
                Event::Reset(at) => orbit.reset(at),
                Event::Motion(enabled) => orbit.set_enabled(enabled),
            }
        }
        let Some(id) = active else {
            orbit.animation = None;
            continue;
        };
        orbit.advance(Instant::now());
        if !selected && orbit.view == before {
            if orbit.animation.is_some() {
                thread::sleep(Duration::from_millis(16));
            }
            continue;
        }
        // A malformed optional asset or unavailable graphics driver should
        // never take down the headset controls. The 2D art remains usable.
        let frame = catch_unwind(AssertUnwindSafe(|| {
            let fresh = renderer.is_none();
            if fresh {
                let scene = Scene::parse(&id.model(&client)?)?;
                renderer = Renderer::new(scene);
                orbit.reveal(Instant::now());
            }
            let pixels = renderer.as_ref()?.frame(orbit.view)?;
            // A driver may compile the pipeline lazily during the first draw.
            // Count the entrance from the first available frame.
            if fresh && let Some(animation) = &mut orbit.animation {
                animation.start = Instant::now();
            }
            Some(pixels)
        }))
        .ok()
        .flatten();
        if frame.is_none() {
            renderer = None;
            active = None;
            orbit.animation = None;
        }
        // Keep at most one undelivered bitmap if the UI is busy.
        let schedule = pending.lock().unwrap().replace((id, frame)).is_none();
        if schedule {
            let latest = pending.clone();
            if ui
                .upgrade_in_event_loop(move |ui| {
                    let ready = latest.lock().unwrap().take();
                    if let Some((id, frame)) = ready {
                        present(&ui, id, frame);
                    }
                })
                .is_err()
            {
                break;
            }
        }
        thread::sleep(Duration::from_millis(16).saturating_sub(started.elapsed()));
    }
}

pub(super) fn install(ui: &MainWindow) -> mpsc::Sender<Event> {
    let (tx, rx) = mpsc::channel();
    let weak = ui.as_weak();
    let enabled = ui.get_motion_enabled();
    let _ = thread::Builder::new()
        .name("oppo-model".into())
        .spawn(move || viewer(weak, rx, enabled));
    let motion = tx.clone();
    ui.on_motion_changed(move |enabled| {
        let _ = motion.send(Event::Motion(enabled));
    });
    let begin = tx.clone();
    ui.on_begin_rotation(move || {
        let _ = begin.send(Event::Begin(Instant::now()));
    });
    let end = tx.clone();
    ui.on_end_rotation(move || {
        let _ = end.send(Event::End(Instant::now()));
    });
    let drag = tx.clone();
    ui.on_rotate_model(move |dx, dy| {
        let _ = drag.send(Event::Drag(dx, dy, Instant::now()));
    });
    let reset = tx.clone();
    ui.on_reset_model(move || {
        let _ = reset.send(Event::Reset(Instant::now()));
    });
    tx
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_speed_is_capped_decays_and_expires_after_holding() {
        let start = Instant::now();
        let release = start + Duration::from_millis(24);
        let throw = |distance, pause| {
            let mut orbit = Orbit::default();
            orbit.set_enabled(true);
            orbit.begin(start);
            orbit.drag(distance, 0., release);
            orbit.end(release + Duration::from_millis(pause));
            orbit
        };
        let mut slow = throw(4., 0);
        let mut fast = throw(80., 0);
        let start_slow = slow.view.yaw;
        let start_fast = fast.view.yaw;
        slow.advance(release + DURATION);
        fast.advance(release + DURATION / 2);
        let half = fast.view.yaw;
        fast.advance(release + DURATION);
        assert!(half - start_fast > fast.view.yaw - half);
        assert!(fast.view.yaw - start_fast > slow.view.yaw - start_slow);
        assert!(fast.view.yaw - start_fast < 0.46);
        assert!(slow.animation.is_none() && fast.animation.is_none());
        assert!(throw(80., 80).animation.is_none());
    }

    #[test]
    fn coast_respects_poles_and_stops_on_pointer_down() {
        let now = Instant::now();
        let mut orbit = Orbit::default();
        orbit.set_enabled(true);
        orbit.begin(now);
        orbit.drag(6., 105., now);
        orbit.end(now);
        orbit.advance(now + DURATION / 2);
        assert_eq!(orbit.view.pitch, FRAC_PI_2);
        let stop = orbit.view;
        orbit.begin(now + DURATION / 2);
        orbit.advance(now + DURATION);
        assert_eq!(orbit.view, stop);
        orbit.end(now + DURATION);
        assert!(orbit.animation.is_none());
    }

    #[test]
    fn reset_uses_the_shortest_arc_and_finishes_exactly_at_home() {
        let now = Instant::now();
        let mut orbit = Orbit::default();
        orbit.set_enabled(true);
        orbit.view.yaw = TAU - 0.05;
        orbit.view.pitch = -1.;
        orbit.reset(now);
        orbit.advance(now + DURATION / 2);
        assert!((orbit.view.yaw - (TAU + (-0.05 + View::default().yaw) / 2.)).abs() < 1e-5);
        assert!(orbit.view.pitch > -1. && orbit.view.pitch < View::default().pitch);
        orbit.advance(now + DURATION);
        assert_eq!(orbit.view, View::default());
        assert!(orbit.animation.is_none());
    }

    #[test]
    fn reveal_is_interruptible_and_reduced_motion_keeps_direct_control() {
        let now = Instant::now();
        let home = View::default();
        let mut orbit = Orbit::default();
        orbit.set_enabled(true);
        orbit.reveal(now);
        assert!(orbit.view.yaw < home.yaw);
        orbit.advance(now + Duration::from_millis(360));
        assert_eq!(orbit.view, home);
        assert!(orbit.animation.is_none());
        orbit.reveal(now);
        orbit.advance(now + Duration::from_millis(80));
        orbit.begin(now + Duration::from_millis(80));
        let interrupted = orbit.view;
        orbit.advance(now + Duration::from_secs(1));
        assert_eq!(orbit.view, interrupted);
        orbit.reset(now);
        orbit.set_enabled(false);
        orbit.reveal(now);
        assert_eq!(orbit.view, home);
        orbit.begin(now);
        orbit.drag(-20., 15., now);
        orbit.end(now);
        assert!(orbit.view.yaw < home.yaw);
        assert!(orbit.animation.is_none());
        orbit.reset(now);
        assert_eq!(orbit.view, home);
    }

    #[test]
    fn view_rotates_and_stays_upright() {
        let mut view = View::default();
        let initial = view;
        view.drag(f32::NAN, 1.);
        assert_eq!(view, initial);
        view.drag(2000., -300.);
        assert!(view.yaw.abs() < TAU);
        assert_eq!(view.pitch, -FRAC_PI_2);
        view.drag(-15., 400.);
        assert_eq!(view.pitch, FRAC_PI_2);
        assert!(Scene::parse(b"glTF").is_none());
    }

    #[test]
    #[ignore = "requires a graphics adapter and official model packages"]
    fn rotate_official_models() {
        let (client, _) = super::super::tests::clients();
        for (product, color) in [(0x06c010, 3), (0x068c10, 1), (0x068c10, 4), (0x061410, 2)] {
            let variant = Variant { product, color };
            let bytes = variant.model(&client).expect("model zip");
            let scene = Scene::parse(&bytes).expect("valid embedded scene");
            let renderer = Renderer::new(scene).expect("GPU initialization");
            let mut first = None;
            for (name, view) in [
                ("front", View::default()),
                (
                    "side",
                    View {
                        yaw: FRAC_PI_2,
                        pitch: 0.,
                    },
                ),
                (
                    "back",
                    View {
                        yaw: 3.04,
                        pitch: 0.32,
                    },
                ),
                (
                    "bottom",
                    View {
                        yaw: 0.,
                        pitch: -FRAC_PI_2,
                    },
                ),
            ] {
                let pixels = renderer.frame(view).expect("frame");
                let w = pixels.width() as usize;
                let h = pixels.height() as usize;
                let opaque = pixels.as_slice().iter().filter(|p| p.a > 128).count();
                assert!(
                    opaque > w * h / 15 && opaque < w * h / 2,
                    "{variant:?} {name}: {opaque}"
                );
                for (i, p) in pixels.as_slice().iter().enumerate() {
                    if i % w == 0 || i % w == w - 1 || i / w == 0 || i / w == h - 1 {
                        assert_eq!(p.a, 0, "clipped {name}");
                    }
                }
                if let Some(initial) = &first {
                    assert!(pixels.as_bytes() != initial);
                } else {
                    first = Some(pixels.as_bytes().to_vec());
                }
                if let Some(folder) = std::env::var_os("OBUDS_PREVIEWS") {
                    image::save_buffer(
                        std::path::PathBuf::from(folder)
                            .join(format!("model-{product:06X}-{color}-{name}.png")),
                        pixels.as_bytes(),
                        pixels.width(),
                        pixels.height(),
                        image::ColorType::Rgba8,
                    )
                    .unwrap();
                }
            }
            assert!(first.unwrap() == renderer.frame(View::default()).unwrap().as_bytes());
        }
    }
}
