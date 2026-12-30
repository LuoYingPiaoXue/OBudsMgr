//! One ANC transaction at a time on this socket. No mode or device identity
//! carries over to a subsequent Bluetooth connection.
use super::{ANC_SEQ_MAX, AncMode, AncStatus, Event, FREE4_DYNAUDIO, Link};
use buds_protocol::{Frame, anc_mode, anc_request, anc_set_request, product_id, product_request};
use std::{
    io,
    time::{Duration, Instant},
};

#[derive(Clone, Copy)]
enum Step {
    Identify,
    Read(Option<AncMode>),
    Write(AncMode),
}

#[derive(Default)]
pub(super) struct Controller {
    identified: bool,
    seq: u8,
    pending: Option<(Step, Instant)>,
}

impl Controller {
    pub(super) fn identifying(&self, seq: u8) -> bool {
        self.seq == seq
            && matches!(self.pending, Some((Step::Identify, end)) if Instant::now() < end)
    }

    fn send(&mut self, link: &mut dyn Link, step: Step) -> io::Result<()> {
        self.seq = self.seq % ANC_SEQ_MAX + 1;
        let bytes = match step {
            Step::Identify => product_request(self.seq),
            Step::Read(_) => anc_request(self.seq),
            Step::Write(mode) => anc_set_request(self.seq, mode),
        };
        link.write_all(&bytes)?;
        link.flush()?;
        let timeout_ms = if matches!(step, Step::Write(_)) {
            700
        } else {
            1500
        };
        self.pending = Some((step, Instant::now() + Duration::from_millis(timeout_ms)));
        Ok(())
    }

    pub(super) fn start(&mut self, link: &mut dyn Link, target: Option<AncMode>) -> io::Result<()> {
        let step = if !self.identified {
            // Never replay a write across the identity check.
            Step::Identify
        } else {
            target.map_or(Step::Read(None), Step::Write)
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
        self.pending = None;
        match step {
            Step::Write(target) => {
                // A lost ACK does not mean the setting failed. Only retry the read.
                self.send(link, Step::Read(Some(target)))?;
                Ok(None)
            }
            Step::Read(Some(_)) => Ok(Some(Event::Anc(AncStatus::Unconfirmed))),
            _ => Ok(Some(Event::Anc(AncStatus::Failed))),
        }
    }

    pub(super) fn receive(
        &mut self,
        link: &mut dyn Link,
        frame: &Frame,
    ) -> io::Result<Option<Event>> {
        let Some((step, _)) = self.pending else {
            if self.identified && frame.cmd == 0x0204 {
                return Ok(anc_mode(frame).map(Event::AncPush));
            }
            return Ok(None);
        };
        if frame.seq != self.seq {
            return Ok(None);
        }
        let result = match (step, frame.cmd) {
            (Step::Identify, 0x8103) => match product_id(frame) {
                Some(FREE4_DYNAUDIO) => {
                    self.identified = true;
                    self.send(link, Step::Read(None))?;
                    return Ok(None);
                }
                Some(_) => AncStatus::Unsupported,
                None => AncStatus::Failed,
            },
            (Step::Write(target), 0x8404) => {
                // Even a successful acknowledgement may leave the old mode active.
                self.send(link, Step::Read(Some(target)))?;
                return Ok(None);
            }
            (Step::Read(target), 0x810c) => match anc_mode(frame) {
                Some(actual) if target.is_some_and(|m| m != actual) => AncStatus::Mismatch(actual),
                Some(actual) => AncStatus::Ready(actual),
                None if target.is_some() => AncStatus::Unconfirmed,
                None => AncStatus::Failed,
            },
            _ => return Ok(None),
        };
        self.pending = None;
        Ok(Some(Event::Anc(result)))
    }
}
