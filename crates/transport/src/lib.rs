//! Platform boundary for classic Bluetooth. Connection and I/O may block.
//! Call from a dedicated device worker. Reads must time out periodically.
use std::{io, time::Duration};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
use linux as platform;
#[cfg(target_os = "macos")]
use macos as platform;
#[cfg(windows)]
use windows as platform;

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
compile_error!("OBudsMgr targets Windows, macOS and Linux desktops.");

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub name: String,
    /// Bluetooth address in the low 48 bits, most significant octet first.
    pub address: u64,
    /// OS link status, independent of our private control socket.
    pub connected: bool,
}

impl Device {
    pub fn address_text(&self) -> String {
        self.address.to_be_bytes()[2..]
            .iter()
            .map(|b| format!("{b:02X}"))
            .collect::<Vec<_>>()
            .join(":")
    }
}

pub trait Link: io::Read + io::Write + Send {}
impl<T: io::Read + io::Write + Send> Link for T {}

/// Service UUIDs are resolved with SDP. The OS owns pairing and audio.
pub trait Transport: Send + Sync + 'static {
    fn paired(&self) -> io::Result<Vec<Device>>;
    fn connect(&self, address: u64, service: u128, timeout: Duration) -> io::Result<Box<dyn Link>>;
}

#[derive(Default)]
pub struct System;

impl Transport for System {
    fn paired(&self) -> io::Result<Vec<Device>> {
        platform::paired()
    }

    fn connect(&self, address: u64, service: u128, timeout: Duration) -> io::Result<Box<dyn Link>> {
        platform::connect(address, service, timeout)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn formats_hardware_address() {
        let device = Device {
            name: "Buds".into(),
            address: 0x019a_2380_00ff,
            connected: true,
        };
        assert_eq!(device.address_text(), "01:9A:23:80:00:FF");
    }
}
