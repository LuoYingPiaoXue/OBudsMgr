//! Windows Bluetooth Classic discovery and RFCOMM client.

use super::{Device, Link};
use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::mem::size_of;
use std::os::windows::io::{AsRawSocket, FromRawSocket, OwnedSocket};
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};
use windows_sys::Win32::Devices::Bluetooth as bt;
use windows_sys::Win32::Foundation::ERROR_NO_MORE_ITEMS;
use windows_sys::Win32::Networking::WinSock as ws;
use windows_sys::core::GUID;

struct DeviceSearch(bt::HBLUETOOTH_DEVICE_FIND);

impl Drop for DeviceSearch {
    fn drop(&mut self) {
        // SAFETY: a successful BluetoothFindFirstDevice transfers this handle to us.
        unsafe { bt::BluetoothFindDeviceClose(self.0) };
    }
}

fn record_device(devices: &mut BTreeMap<u64, Device>, info: &bt::BLUETOOTH_DEVICE_INFO) {
    // SAFETY: Windows fills the address union with a BTH_ADDR (48 significant bits).
    let address = unsafe { info.Address.Anonymous.ullLong } & 0xffff_ffff_ffff;
    if address == 0 {
        return;
    }
    let end = info
        .szName
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(info.szName.len());
    let name = String::from_utf16_lossy(&info.szName[..end]);
    let device = devices.entry(address).or_insert_with(|| Device {
        address,
        name: String::new(),
        connected: false,
    });
    // Multiple radios can have different cached names for the same peer.
    if !name.is_empty() && (device.name.is_empty() || info.fConnected != 0) {
        device.name = name;
    }
    device.connected |= info.fConnected != 0;
}

pub(super) fn paired() -> io::Result<Vec<Device>> {
    // All local radios, no radio inquiry or pairing dialog.
    let params = bt::BLUETOOTH_DEVICE_SEARCH_PARAMS {
        dwSize: size_of::<bt::BLUETOOTH_DEVICE_SEARCH_PARAMS>() as u32,
        fReturnAuthenticated: 1,
        fReturnConnected: 1,
        ..Default::default()
    };
    let mut info = bt::BLUETOOTH_DEVICE_INFO {
        dwSize: size_of::<bt::BLUETOOTH_DEVICE_INFO>() as u32,
        ..Default::default()
    };
    let mut devices = BTreeMap::new();
    // SAFETY: both size-tagged structs are initialized and live through the call.
    let handle = unsafe { bt::BluetoothFindFirstDevice(&params, &mut info) };
    let search = (!handle.is_null()).then(|| DeviceSearch(handle));
    if let Some(search) = &search {
        loop {
            record_device(&mut devices, &info);
            // SAFETY: search owns a live enumeration handle, info is writable.
            if unsafe { bt::BluetoothFindNextDevice(search.0, &mut info) } == 0 {
                break;
            }
        }
    }
    // FindFirst and FindNext use the same sentinel. Read it before closing the handle.
    let error = io::Error::last_os_error();
    if error.raw_os_error() != Some(ERROR_NO_MORE_ITEMS as i32) {
        return Err(error);
    }
    Ok(devices.into_values().collect())
}

struct Winsock;

impl Winsock {
    fn start() -> io::Result<Self> {
        let mut data = ws::WSADATA::default();
        // SAFETY: data is a writable WSADATA. WSAStartup returns the error directly.
        match unsafe { ws::WSAStartup(0x0202, &mut data) } {
            0 => Ok(Self),
            code => Err(io::Error::from_raw_os_error(code)),
        }
    }
}

impl Drop for Winsock {
    fn drop(&mut self) {
        // SAFETY: each successful WSAStartup has one matching WSACleanup.
        unsafe { ws::WSACleanup() };
    }
}

struct Rfcomm {
    // Fields drop in declaration order, so closesocket precedes WSACleanup.
    socket: OwnedSocket,
    _winsock: Winsock,
}

fn last_socket_error() -> io::Error {
    // SAFETY: this reads only the caller's thread-local socket error.
    io::Error::from_raw_os_error(unsafe { ws::WSAGetLastError() })
}

enum Ready {
    Connect,
    Read,
    Write,
}

impl Rfcomm {
    fn raw(&self) -> ws::SOCKET {
        self.socket.as_raw_socket() as ws::SOCKET
    }

    // Keep the socket nonblocking even after connection. A read timeout should
    // leave the stream usable for the next poll, including after a partial frame.
    fn wait(&self, event: Ready, timeout: Duration) -> io::Result<()> {
        let mut ready = ws::FD_SET {
            fd_count: 1,
            ..Default::default()
        };
        ready.fd_array[0] = self.raw();
        let mut failed = ready;
        let (read, write, except) = match event {
            Ready::Connect => (null_mut(), &raw mut ready, &raw mut failed),
            Ready::Read => (&raw mut ready, null_mut(), null_mut()),
            Ready::Write => (null_mut(), &raw mut ready, null_mut()),
        };
        let limit = ws::TIMEVAL {
            tv_sec: timeout.as_secs().min(i32::MAX as u64) as i32,
            tv_usec: timeout.subsec_micros() as i32,
        };
        // SAFETY: each non-null set is distinct, contains our socket, and is
        // writable for the duration of select. Winsock ignores the first argument.
        match unsafe { ws::select(0, read, write, except, &limit) } {
            ws::SOCKET_ERROR => Err(last_socket_error()),
            0 => Err(io::ErrorKind::TimedOut.into()),
            _ if matches!(event, Ready::Connect) && failed.fd_count != 0 => {
                let mut code = 0i32;
                let mut len = size_of::<i32>() as i32;
                // SAFETY: SO_ERROR outputs a single integer into the provided buffer.
                let result = unsafe {
                    ws::getsockopt(
                        self.raw(),
                        ws::SOL_SOCKET,
                        ws::SO_ERROR,
                        (&raw mut code).cast(),
                        &mut len,
                    )
                };
                if result == ws::SOCKET_ERROR {
                    Err(last_socket_error())
                } else if code == 0 {
                    Err(io::ErrorKind::ConnectionRefused.into())
                } else {
                    Err(io::Error::from_raw_os_error(code))
                }
            }
            _ => Ok(()),
        }
    }
}

fn endpoint(address: u64, service: u128) -> bt::SOCKADDR_BTH {
    bt::SOCKADDR_BTH {
        addressFamily: bt::AF_BTH,
        btAddr: address,
        serviceClassId: GUID::from_u128(service),
        // Ask Windows to resolve the vendor service via SDP.
        port: 0,
    }
}

pub(super) fn connect(address: u64, service: u128, timeout: Duration) -> io::Result<Box<dyn Link>> {
    let winsock = Winsock::start()?;
    // SAFETY: request a new, non-inheritable RFCOMM stream from the default provider.
    let raw = unsafe {
        ws::WSASocketW(
            bt::AF_BTH.into(),
            ws::SOCK_STREAM,
            bt::BTHPROTO_RFCOMM as i32,
            null(),
            0,
            ws::WSA_FLAG_NO_HANDLE_INHERIT | ws::WSA_FLAG_OVERLAPPED,
        )
    };
    if raw == ws::INVALID_SOCKET {
        return Err(last_socket_error());
    }
    let link = Rfcomm {
        // SAFETY: raw is a new socket and has no other owner.
        socket: unsafe { OwnedSocket::from_raw_socket(raw as _) },
        _winsock: winsock,
    };
    // SAFETY: FIONBIO takes a pointer to a u_long with 1 for nonblocking.
    if unsafe { ws::ioctlsocket(raw, ws::FIONBIO, &mut 1) } == ws::SOCKET_ERROR {
        return Err(last_socket_error());
    }
    let peer = endpoint(address, service);
    let started = Instant::now();
    // SAFETY: the address family matches the socket, and the packed address
    // remains valid for the whole call.
    let status = unsafe {
        ws::connect(
            raw,
            (&raw const peer).cast(),
            size_of::<bt::SOCKADDR_BTH>() as i32,
        )
    };
    if status == ws::SOCKET_ERROR {
        let error = last_socket_error();
        if error.raw_os_error() != Some(ws::WSAEWOULDBLOCK) {
            return Err(error);
        }
        link.wait(Ready::Connect, timeout.saturating_sub(started.elapsed()))?;
    }
    Ok(Box::new(link))
}

impl Read for Rfcomm {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        self.wait(Ready::Read, Duration::from_millis(200))?;
        let len = buf.len().min(i32::MAX as usize) as i32;
        // SAFETY: the buffer holds at least len writable bytes.
        match unsafe { ws::recv(self.raw(), buf.as_mut_ptr(), len, 0) } {
            ws::SOCKET_ERROR => Err(last_socket_error()),
            n => Ok(n as usize),
        }
    }
}

impl Write for Rfcomm {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        self.wait(Ready::Write, Duration::from_secs(2))?;
        let len = buf.len().min(i32::MAX as usize) as i32;
        // SAFETY: the buffer holds at least len readable bytes.
        match unsafe { ws::send(self.raw(), buf.as_ptr(), len, 0) } {
            ws::SOCKET_ERROR => Err(last_socket_error()),
            n => Ok(n as usize),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_read_preserves_stream_and_peer_close_is_eof() -> io::Result<()> {
        // Exercise the Winsock stream code on loopback without a Bluetooth radio.
        use std::net::{Ipv4Addr, TcpListener, TcpStream};

        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let socket = TcpStream::connect_timeout(&listener.local_addr()?, Duration::from_secs(2))?;
        socket.set_nonblocking(true)?;
        let mut link = Rfcomm {
            socket: socket.into(),
            _winsock: Winsock::start()?,
        };
        let (mut peer, _) = listener.accept()?;
        peer.set_read_timeout(Some(Duration::from_secs(2)))?;
        let mut byte = [0];
        assert_eq!(
            link.read(&mut byte).unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
        peer.write_all(&[0xaa])?;
        link.read_exact(&mut byte)?;
        assert_eq!(byte, [0xaa]);
        link.write_all(&[0x07])?;
        peer.read_exact(&mut byte)?;
        assert_eq!(byte, [0x07]);
        drop(peer);
        assert_eq!(link.read(&mut byte)?, 0);
        Ok(())
    }

    #[test]
    fn enumeration_prefers_live_name_and_merges_radios() {
        let mut entries = BTreeMap::new();
        let mut info = bt::BLUETOOTH_DEVICE_INFO::default();
        info.Address.Anonymous.ullLong = 0x1122_3344_5566;
        info.szName[..4].copy_from_slice(&[65, 66, 0, 67]);
        record_device(&mut entries, &info);
        assert_eq!(entries[&0x1122_3344_5566].name, "AB");
        info.fConnected = 1;
        info.szName[..2].copy_from_slice(&[0x8033, 0x673a]);
        record_device(&mut entries, &info);
        info.fConnected = 0;
        info.szName[0] = 0;
        record_device(&mut entries, &info);
        assert_eq!(entries.len(), 1);
        let device = &entries[&0x1122_3344_5566];
        assert_eq!(device.name, "耳机");
        assert!(device.connected);
    }

    #[test]
    fn sdp_endpoint_keeps_address_and_vendor_guid_order() {
        let peer = endpoint(0xaabb_ccdd_eeff, 0x0000079a_d102_11e1_9b23_00025b00a5a5);
        // Copy fields out of the packed Windows struct before borrowing them.
        let (address, port, guid) = (peer.btAddr, peer.port, peer.serviceClassId);
        assert_eq!(address, 0xaabb_ccdd_eeff);
        assert_eq!(port, 0);
        assert_eq!(
            (guid.data1, guid.data2, guid.data3),
            (0x79a, 0xd102, 0x11e1)
        );
        assert_eq!(guid.data4, [0x9b, 0x23, 0, 2, 0x5b, 0, 0xa5, 0xa5]);
    }
}
