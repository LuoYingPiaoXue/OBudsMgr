//! Per-link EQ transaction. Identify the product and refine its allowed slots
//! with the firmware version. A write is never replayed, even if its ACK is lost.
use super::{ANC_SEQ_MAX, EQ_SEQ_MAX, EqProfile, EqStatus, Event, Link};
use buds_protocol::{
    Frame, eq_preset, eq_request, eq_set_request, firmware_request, firmware_version, product_id,
    product_request,
};
use std::{
    io,
    time::{Duration, Instant},
};

#[derive(Clone, Copy)]
enum Step {
    Identify,
    Firmware,
    Read(Option<u8>),
    Write(u8),
}

#[derive(Default)]
pub(super) struct Controller {
    profile: EqProfile,
    confirmed: Option<u8>,
    seq: u8,
    pending: Option<(Step, Instant)>,
}

impl Controller {
    pub(super) fn identifying(&self, seq: u8) -> bool {
        self.seq == seq
            && matches!(self.pending, Some((Step::Identify, end)) if Instant::now() < end)
    }

    fn finish(&mut self, status: EqStatus) -> Event {
        self.pending = None;
        self.confirmed = status.confirmed();
        Event::Eq(status)
    }

    fn send(&mut self, link: &mut dyn Link, step: Step) -> io::Result<Option<Event>> {
        self.seq = match self.seq {
            0 | EQ_SEQ_MAX => ANC_SEQ_MAX + 1,
            seq => seq + 1,
        };
        let bytes = match step {
            Step::Identify => product_request(self.seq),
            Step::Firmware => firmware_request(self.seq),
            Step::Read(_) => eq_request(self.seq),
            Step::Write(slot) => {
                // Enforce the same checks as the session against this socket's
                // own last read. A write cannot initiate product discovery.
                if self.confirmed.is_none_or(|current| current == slot)
                    || !self.profile.allows(slot)
                {
                    return Ok(Some(self.finish(EqStatus::Failed)));
                }
                let Some(bytes) = eq_set_request(self.seq, self.profile, slot) else {
                    return Ok(Some(self.finish(EqStatus::Failed)));
                };
                bytes
            }
        };
        link.write_all(&bytes)?;
        link.flush()?;
        self.confirmed = None;
        let timeout_ms = if matches!(step, Step::Write(_)) {
            700
        } else {
            1500
        };
        self.pending = Some((step, Instant::now() + Duration::from_millis(timeout_ms)));
        // Publish the product and firmware as they become available, even
        // when the subsequent preset query fails.
        Ok(matches!(step, Step::Firmware | Step::Read(None))
            .then_some(Event::EqProfile(self.profile)))
    }

    pub(super) fn start(
        &mut self,
        link: &mut dyn Link,
        target: Option<u8>,
    ) -> io::Result<Option<Event>> {
        if self.pending.is_some() {
            return Ok(None);
        }
        let step = match target {
            Some(slot) => Step::Write(slot),
            None if self.profile == EqProfile::default() => Step::Identify,
            None => Step::Read(None),
        };
        self.send(link, step)
    }

    pub(super) fn expire(&mut self, link: &mut dyn Link) -> io::Result<Option<Event>> {
        let Some((step, deadline)) = self.pending else {
            return Ok(None);
        };
        if Instant::now() < deadline {
            return Ok(None);
        }
        match step {
            Step::Firmware => self.send(link, Step::Read(None)),
            Step::Write(slot) => self.send(link, Step::Read(Some(slot))),
            Step::Read(Some(_)) => Ok(Some(self.finish(EqStatus::Unconfirmed))),
            _ => Ok(Some(self.finish(EqStatus::Failed))),
        }
    }

    pub(super) fn receive(
        &mut self,
        link: &mut dyn Link,
        frame: &Frame,
    ) -> io::Result<Option<Event>> {
        let Some((step, deadline)) = self.pending else {
            return Ok(None);
        };
        if frame.seq != self.seq {
            return Ok(None);
        }
        // A blocking read may have crossed the deadline since the last poll.
        if Instant::now() >= deadline {
            return self.expire(link);
        }
        let status = match (step, frame.cmd) {
            (Step::Identify, 0x8103) => match product_id(frame) {
                Some(id) => {
                    let Some(profile) = EqProfile::for_product(id) else {
                        return Ok(Some(self.finish(EqStatus::Unsupported)));
                    };
                    self.profile = profile;
                    return self.send(link, Step::Firmware);
                }
                None => EqStatus::Failed,
            },
            (Step::Firmware, 0x8105) => {
                self.profile = self.profile.with_firmware(firmware_version(frame));
                return self.send(link, Step::Read(None));
            }
            (Step::Write(slot), 0x8406) => return self.send(link, Step::Read(Some(slot))),
            (Step::Read(target), 0x810f) => match eq_preset(frame) {
                Some(slot) if target.is_some_and(|t| t != slot) => EqStatus::Mismatch(slot),
                Some(slot) => EqStatus::Ready(slot),
                None if target.is_some() => EqStatus::Unconfirmed,
                None => EqStatus::Failed,
            },
            _ => return Ok(None),
        };
        Ok(Some(self.finish(status)))
    }
}
