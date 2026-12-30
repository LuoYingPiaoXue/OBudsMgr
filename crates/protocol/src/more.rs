//! Extra Free4 settings. Both models request the same switch IDs. A missing
//! answer is unknown, not an off switch. No paired device addresses are kept.
//! https://github.com/spizganed/QuickBuds/blob/4c593a31a89005b0e9c334776f374cc2390a06bc/docs/OPPO-PROTOCOL.md#19-dual-connection
use super::{Frame, request};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DualDevice {
    pub name: String,
    pub local: bool,
}

#[derive(Default, Clone, Debug, PartialEq, Eq)]
pub struct MoreSettings {
    pub dual: Option<bool>,
    pub smart_pause: Option<bool>,
    pub spatial: Option<bool>,
    pub golden: Option<bool>,
    pub hi_res: Option<bool>,
    pub game: Option<bool>,
    pub volume: Option<u8>,
    /// Left, right, charging case. Keep missing components separate.
    pub firmware: [Option<u16>; 3],
    pub devices: Option<Vec<DualDevice>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Feature {
    SmartPause = 0x04,
    Game = 0x06,
    Dual = 0x11,
    Spatial = 0x1b,
}

impl Feature {
    pub fn value(self, state: &MoreSettings) -> Option<bool> {
        match self {
            Self::SmartPause => state.smart_pause,
            Self::Game => state.game,
            Self::Dual => state.dual,
            Self::Spatial => state.spatial,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MoreChange {
    Switch(Feature, bool),
    Volume(u8),
}

impl MoreChange {
    pub fn matches(self, state: &MoreSettings) -> Option<bool> {
        Some(match self {
            Self::Switch(key, value) => key.value(state)? == value,
            Self::Volume(level) => state.volume? == level,
        })
    }

    pub fn allowed(self, state: &MoreSettings) -> bool {
        if self.matches(state) != Some(false) {
            return false;
        }
        match self {
            Self::Switch(Feature::Spatial, true) => state.hi_res == Some(false),
            Self::Volume(level) => (1..=10).contains(&level),
            _ => true,
        }
    }

    pub fn query(self) -> MoreQuery {
        match self {
            Self::Switch(..) => MoreQuery::Switches,
            Self::Volume(_) => MoreQuery::Volume,
        }
    }

    pub fn request(self, seq: u8) -> Vec<u8> {
        match self {
            Self::Switch(key, on) => request(0x0403, seq, &[key as u8, u8::from(on)]),
            Self::Volume(level @ 1..=10) => request(0x0427, seq, &[level]),
            Self::Volume(_) => Vec::new(),
        }
    }

    pub fn ack(self) -> u16 {
        match self {
            Self::Switch(..) => 0x8403,
            Self::Volume(_) => 0x8427,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MoreQuery {
    Switches,
    Devices,
    Volume,
    Firmware,
}

impl MoreQuery {
    pub fn request(self, seq: u8) -> Vec<u8> {
        match self {
            Self::Switches => request(0x010d, seq, &[8, 5, 4, 11, 17, 24, 6, 27, 28]),
            Self::Devices => request(0x0112, seq, &[]),
            Self::Volume => request(0x0130, seq, &[]),
            Self::Firmware => super::firmware_request(seq),
        }
    }

    pub fn response(self) -> u16 {
        match self {
            Self::Switches => 0x810d,
            Self::Devices => 0x8112,
            Self::Volume => 0x8130,
            Self::Firmware => 0x8105,
        }
    }

    pub fn parse(self, frame: &Frame, state: &mut MoreSettings) -> bool {
        if frame.cmd != self.response() {
            return false;
        }
        let [0, data @ ..] = frame.payload.as_slice() else {
            return false;
        };
        match self {
            Self::Switches => switches(data, state, false),
            Self::Devices => devices(data, state),
            Self::Volume => {
                let &[level @ 1..=10] = data else {
                    return false;
                };
                state.volume = Some(level);
                true
            }
            Self::Firmware => {
                let Some(values) = super::eq::firmware_parts(frame) else {
                    return false;
                };
                if values.iter().all(Option::is_none) {
                    return false;
                }
                state.firmware = values;
                true
            }
        }
    }
}

fn switches(data: &[u8], state: &mut MoreSettings, push: bool) -> bool {
    let [count, pairs @ ..] = data else {
        return false;
    };
    if pairs.len() != usize::from(*count) * 2 {
        return false;
    }
    let mut seen = [false; 256];
    let mut next = MoreSettings::default();
    let mut any = false;
    for &[id, raw] in pairs.as_chunks::<2>().0 {
        if std::mem::replace(&mut seen[id as usize], true) {
            return false;
        }
        let Some(on) = boolean(raw) else {
            continue;
        };
        match id {
            0x04 => next.smart_pause = Some(on),
            0x06 => next.game = Some(on),
            0x0b => next.golden = Some(on),
            0x11 => next.dual = Some(on),
            0x18 => next.hi_res = Some(on),
            0x1b => next.spatial = Some(on),
            _ => continue,
        }
        any = true;
    }
    if !any {
        return false;
    }
    // A push is a delta. A complete query replaces all previous switch values.
    let merge = |new: Option<bool>, old| if push { new.or(old) } else { new };
    state.smart_pause = merge(next.smart_pause, state.smart_pause);
    state.game = merge(next.game, state.game);
    state.golden = merge(next.golden, state.golden);
    state.dual = merge(next.dual, state.dual);
    state.hi_res = merge(next.hi_res, state.hi_res);
    state.spatial = merge(next.spatial, state.spatial);
    true
}

fn boolean(raw: u8) -> Option<bool> {
    match raw {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    }
}

fn devices(data: &[u8], state: &mut MoreSettings) -> bool {
    let Some((&count, mut rest)) = data.split_first() else {
        return false;
    };
    let mut active = Vec::new();
    for _ in 0..count {
        let [_, _, _, _, _, _, len, tail @ ..] = rest else {
            return false;
        };
        let Some((record, after)) = tail.split_at_checked(usize::from(*len)) else {
            return false;
        };
        let [status, flags, size, name @ ..] = record else {
            return false;
        };
        if usize::from(*size) != name.len() {
            return false;
        }
        rest = after;
        if *status != 2 {
            continue;
        }
        let name: String = String::from_utf8_lossy(name)
            .chars()
            .filter(|c| {
                !c.is_control() && !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            })
            .collect();
        active.push(DualDevice {
            name: name.trim().to_string(),
            local: flags & 1 != 0,
        });
    }
    if !rest.is_empty() {
        return false;
    }
    active.sort_by_key(|d| !d.local);
    state.devices = Some(active);
    true
}

pub fn more_push(frame: &Frame, state: &mut MoreSettings) -> bool {
    match (frame.cmd, frame.payload.as_slice()) {
        (0x0503, data) => switches(data, state, true),
        (0x0204, [6, rest @ ..]) => devices(rest, state),
        (0x0204, &[5, raw]) if raw <= 1 => {
            state.game = Some(raw == 1);
            true
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests;
