//! Save the last working headset. Ongoing connection monitoring belongs to
//! the Bluetooth session, so it also works with the window hidden.
use crate::{Phase, State, preferences::Preferences};

impl Preferences {
    // An in-progress or failed connection must never replace the last working one.
    pub fn remember(&mut self, state: &State) -> bool {
        if state.phase != Phase::Connected {
            return false;
        }
        let Some(device) = state
            .devices
            .iter()
            .find(|d| Some(d.address) == state.active)
        else {
            return false;
        };
        if self.last_device == state.active && self.last_name == device.name {
            return false;
        }
        self.last_device = state.active;
        self.last_name.clone_from(&device.name);
        true
    }

    pub fn last_label(&self) -> &str {
        if self.last_device.is_some() && self.last_name.trim().is_empty() {
            "未命名蓝牙设备"
        } else {
            &self.last_name
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::presenter;

    #[test]
    fn only_successful_connections_change_the_saved_target() {
        let mut prefs = Preferences {
            last_device: Some(2),
            ..Default::default()
        };
        let mut state = presenter::example(0);
        for phase in [Phase::Connecting, Phase::Error, Phase::Idle] {
            state.phase = phase;
            assert!(!prefs.remember(&state));
            assert_eq!(prefs.last_device, Some(2));
        }
        state.phase = Phase::Connected;
        assert!(prefs.remember(&state));
        assert_eq!(prefs.last_device, Some(1));
        assert!(!prefs.remember(&state));
        state.devices[0].name.clear();
        assert!(prefs.remember(&state));
        assert_eq!(prefs.last_label(), "未命名蓝牙设备");
    }
}
