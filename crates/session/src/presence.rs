//! Observe the OS connection in the existing session, even with no visible
//! window. A probe reads cached devices only. It never initiates Bluetooth
//! discovery, pairs a device, or changes the visible phase to Scanning.
use super::{Device, Event, Instant, Job, PRIMARY, Phase, Session, Worker};
use std::time::Duration;

// Give the control service a second chance to start after the audio link.
// One attempt already includes fallback to the alternate service.
const MAX_ATTEMPTS: u8 = 2;

pub(super) struct Follow {
    address: u64,
    attempts: u8,
    connecting: bool,
    next: Instant,
}

impl Follow {
    fn new(address: u64) -> Self {
        Self {
            address,
            attempts: 0,
            connecting: false,
            next: Instant::now(),
        }
    }

    fn observe(&mut self, online: bool) -> bool {
        if !online {
            self.attempts = 0;
            return false;
        }
        if self.attempts == MAX_ATTEMPTS {
            return false;
        }
        self.attempts += 1;
        true
    }
}

impl Session {
    pub(super) fn set_auto_connect(&mut self, target: Option<u64>) {
        if self.follow.as_ref().map(|f| f.address) == target {
            return;
        }
        if self.state.phase == Phase::Connecting
            && self.follow.as_ref().is_some_and(|f| f.connecting)
        {
            // Cancel only our unfinished attempt. Leave manual requests and
            // already established connections alone.
            self.stop(Phase::Idle, "已取消自动连接");
        } else if self.probing() {
            // Dropping this receiver invalidates a late result from the old target.
            self.worker = None;
        }
        self.follow = target.map(Follow::new);
    }

    pub(super) fn pause_auto_connect(&mut self) {
        if let Some(follow) = &mut self.follow {
            follow.connecting = false;
            follow.attempts = MAX_ATTEMPTS;
            follow.next = Instant::now() + self.timing.presence;
        }
    }

    pub(super) fn link_established(&mut self) {
        if let (Some(follow), Some(address)) = (&mut self.follow, self.state.active) {
            // A manual choice becomes the new target only on a valid reading.
            *follow = Follow::new(address);
        }
    }

    pub(super) fn link_lost(&mut self) {
        use super::FindStatus;
        if matches!(
            self.state.find,
            FindStatus::Starting
                | FindStatus::Ringing
                | FindStatus::Stopping
                | FindStatus::Unconfirmed
        ) {
            // Don't obscure a lost locate-tone warning with a new connection.
            self.follow = None;
        } else if let Some(follow) = &mut self.follow {
            follow.connecting = false;
            follow.next = Instant::now() + self.timing.presence;
        }
    }

    pub(super) fn waiting_for(&self) -> Option<u64> {
        self.follow
            .as_ref()
            .filter(|f| self.state.phase == Phase::Idle && f.attempts < MAX_ATTEMPTS)
            .map(|f| f.address)
    }

    pub(super) fn next_probe(&self) -> Option<Instant> {
        self.follow
            .as_ref()
            .filter(|_| {
                self.worker.is_none() && matches!(self.state.phase, Phase::Idle | Phase::Error)
            })
            .map(|f| f.next)
    }

    pub(super) fn probe(&mut self) {
        self.worker = Some(Worker::launch(
            self.transport.clone(),
            Job::Scan,
            Duration::from_secs(12),
        ));
    }

    pub(super) fn probing(&self) -> bool {
        matches!(self.state.phase, Phase::Idle | Phase::Error)
            && matches!(self.worker.as_ref().map(|w| w.job), Some(Job::Scan))
    }

    /// A failed enumeration is not proof of a disconnect. Keep the last
    /// snapshot and retry later without waking the UI or resetting a pause.
    pub(super) fn finish_probe(&mut self, event: Event) -> bool {
        self.worker = None;
        let Some(follow) = &mut self.follow else {
            return false;
        };
        follow.next = Instant::now() + self.timing.presence;
        let Event::Devices(devices) = event else {
            return false;
        };
        let address = follow.address;
        let target = devices.iter().find(|d| d.address == address);
        let online = target.is_some_and(|d| d.connected);
        if follow.observe(online) {
            follow.connecting = true;
            self.state.devices = sorted(devices);
            self.connect(address, PRIMARY);
            return true;
        }
        // Don't reorder the picker because some unrelated device changed.
        let changed = self.state.devices.iter().find(|d| d.address == address) != target;
        let recovered = !online && self.state.phase == Phase::Error;
        if recovered {
            self.stop(Phase::Idle, "等待耳机连接到电脑");
        }
        if changed || recovered {
            self.state.devices = sorted(devices);
        }
        changed || recovered || self.state.waiting_for != self.waiting_for()
    }
}

pub(super) fn sorted(mut devices: Vec<Device>) -> Vec<Device> {
    devices.sort_by_cached_key(|d| {
        let name = d.name.to_ascii_lowercase();
        let related = ["oppo", "enco", "oneplus", "realme", "一加", "真我"]
            .iter()
            .any(|s| name.contains(s));
        (!related, !d.connected, name, d.address)
    });
    devices
}

pub(super) async fn wait(deadline: Option<Instant>) {
    match deadline {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retries_are_bounded_per_online_period() {
        let mut follow = Follow::new(1);
        for _ in 0..100 {
            assert!(!follow.observe(false));
        }
        assert!(follow.observe(true));
        assert!(follow.observe(true));
        for _ in 0..100 {
            assert!(!follow.observe(true));
        }
        assert!(!follow.observe(false));
        assert!(follow.observe(true));
    }
}
