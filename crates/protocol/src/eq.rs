//! Free4 EQ slots are not the order in the mobile app. See the two product entries:
//! https://github.com/spizganed/QuickBuds/blob/4c593a31a89005b0e9c334776f374cc2390a06bc/app/src/main/assets/models.json#L154-L166
use super::{Frame, request};

const STANDARD: u32 = 0x068c10;
const DYNAUDIO: u32 = 0x06c010;

/// Created only from the product reply, never from a Bluetooth display name.
/// The default profile has no available slots.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct EqProfile {
    product: u32,
    firmware: Option<u16>,
}

impl EqProfile {
    /// Present only when this profile was built from the device's product reply.
    pub fn product_id(self) -> Option<u32> {
        (self.product != 0).then_some(self.product)
    }

    pub fn for_product(product: u32) -> Option<Self> {
        matches!(product, STANDARD | DYNAUDIO).then_some(Self {
            product,
            firmware: None,
        })
    }

    pub fn with_firmware(self, firmware: Option<u16>) -> Self {
        Self { firmware, ..self }
    }

    pub fn allows(self, slot: u8) -> bool {
        if !matches!(self.product, STANDARD | DYNAUDIO) {
            return false;
        }
        let fw = self.firmware.unwrap_or_default();
        match slot {
            0..=2 => true,
            3 => self.product == DYNAUDIO,
            7 => fw >= 118,
            8 => self.product == DYNAUDIO && fw >= 136,
            _ => false,
        }
    }
}

pub fn firmware_request(seq: u8) -> Vec<u8> {
    request(0x0105, seq, &[])
}

/// After status and count, the reply lists comma-separated triples.
/// Use the lower nonzero type-2 earbud version, excluding the charging case.
pub fn firmware_version(frame: &Frame) -> Option<u16> {
    let [left, right, _] = firmware_parts(frame)?;
    [left, right].into_iter().flatten().min()
}

pub(super) fn firmware_parts(frame: &Frame) -> Option<[Option<u16>; 3]> {
    let (0x8105, [0, count, data @ ..]) = (frame.cmd, frame.payload.as_slice()) else {
        return None;
    };
    let mut fields = std::str::from_utf8(data)
        .ok()?
        .trim_end_matches('\0')
        .split(',');
    let mut version = [None; 3];
    for _ in 0..*count {
        let (device, kind, value) = (fields.next()?, fields.next()?, fields.next()?);
        if matches!(device, "1" | "2" | "3") && kind == "2" {
            let slot = device.parse::<usize>().ok()? - 1;
            // Some models provide non-numeric case data. Still allow EQ
            // firmware gating to use the confirmed values for the earbuds.
            if slot == 2 && value.parse::<u16>().is_err() {
                continue;
            }
            let n = value.parse::<u16>().ok()?;
            if n != 0 {
                version[slot] = Some(n.min(version[slot].unwrap_or(n)));
            }
        }
    }
    if fields.next().is_some() {
        return None;
    }
    Some(version)
}

pub fn eq_request(seq: u8) -> Vec<u8> {
    request(0x010f, seq, &[])
}

/// A successful reply contains a status byte and a single slot, including slot 0.
pub fn eq_preset(frame: &Frame) -> Option<u8> {
    match (frame.cmd, frame.payload.as_slice()) {
        (0x810f, &[0, slot]) => Some(slot),
        _ => None,
    }
}

/// Only the subsequent 0x010f read confirms which preset was applied.
pub fn eq_set_request(seq: u8, profile: EqProfile, slot: u8) -> Option<Vec<u8>> {
    profile.allows(slot).then(|| request(0x0406, seq, &[slot]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn free4_slots_follow_product_and_earbud_firmware() {
        let slots = |p: EqProfile| (0..=u8::MAX).filter(|s| p.allows(*s)).collect::<Vec<_>>();
        assert!(EqProfile::for_product(0x123456).is_none());
        assert!(slots(EqProfile::default().with_firmware(Some(200))).is_empty());
        let base = EqProfile::for_product(STANDARD).unwrap();
        let special = EqProfile::for_product(DYNAUDIO).unwrap();
        assert_eq!(slots(base), [0, 1, 2]);
        assert_eq!(slots(special), [0, 1, 2, 3]);
        assert_eq!(slots(base.with_firmware(Some(117))), [0, 1, 2]);
        assert_eq!(slots(base.with_firmware(Some(118))), [0, 1, 2, 7]);
        assert_eq!(slots(base.with_firmware(Some(138))), [0, 1, 2, 7]);
        assert_eq!(slots(special.with_firmware(Some(135))), [0, 1, 2, 3, 7]);
        assert_eq!(slots(special.with_firmware(Some(136))), [0, 1, 2, 3, 7, 8]);
        assert_eq!(
            eq_set_request(0x87, special, 3).unwrap(),
            [0xaa, 8, 0, 0, 6, 4, 0x87, 1, 0, 3]
        );
        assert_eq!(eq_set_request(0x87, base, 3), None);
    }

    #[test]
    fn firmware_requires_a_well_formed_reply_and_ignores_the_case() {
        assert_eq!(firmware_request(9), [0xaa, 7, 0, 0, 5, 1, 9, 0, 0]);
        let parse = |payload: &[u8]| {
            firmware_version(&Frame {
                cmd: 0x8105,
                seq: 9,
                payload: payload.to_vec(),
            })
        };
        assert_eq!(parse(b"\x00\x041,2,138,2,2,136,3,1,01,3,2,105"), Some(136));
        assert_eq!(parse(b"\x00\x021,2,0,2,2,118"), Some(118));
        assert_eq!(parse(b"\x00\x013,2,105"), None);
        assert_eq!(parse(b"\x02\x011,2,138"), None);
        assert_eq!(parse(b"\x00\x021,2,138"), None);
        assert_eq!(parse(b"\x00\x011,2,138,2,2,116"), None);
        assert_eq!(parse(b"\x00\x011,2,abc"), None);
    }
}
