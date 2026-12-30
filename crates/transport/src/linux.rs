//! Reserved for the BlueZ / RFCOMM implementation.
use super::{Device, Link};
use std::{io, time::Duration};

const REASON: &str = "Linux 蓝牙后端尚未实现（BlueZ / RFCOMM）";

pub(super) fn paired() -> io::Result<Vec<Device>> {
    Err(io::Error::new(io::ErrorKind::Unsupported, REASON))
}

pub(super) fn connect(
    _address: u64,
    _service: u128,
    _timeout: Duration,
) -> io::Result<Box<dyn Link>> {
    Err(io::Error::new(io::ErrorKind::Unsupported, REASON))
}
