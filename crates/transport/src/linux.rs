//! BlueZ handles pairing, SDP and RFCOMM setup. Each attempt has a separate
//! bus connection so a cancelled attempt cannot deliver a socket to a new one.
mod devices;
mod stream;

use super::{Device, Link};
use std::{
    collections::HashMap,
    io::{self, Read, Write},
    sync::{Arc, Weak, mpsc},
    time::{Duration, Instant},
};
use stream::Stream;
use zbus::{
    blocking::{Connection, connection::Builder},
    fdo,
    message::Header,
    zvariant::{ObjectPath, OwnedFd, OwnedObjectPath, OwnedValue, Value},
};

const BLUEZ: &str = "org.bluez";
const MANAGER: &str = "org.bluez.ProfileManager1";
const PROFILE: ObjectPath<'static> = ObjectPath::from_static_str_unchecked("/org/obudsmgr/Client");

fn system_bus(timeout: Duration) -> io::Result<Connection> {
    Builder::system()
        .and_then(|builder| builder.method_timeout(timeout).build())
        .map_err(|_| io::Error::other("无法访问系统 D-Bus，请检查蓝牙服务和用户权限"))
}

pub(super) fn paired() -> io::Result<Vec<Device>> {
    devices::paired(&system_bus(Duration::from_secs(4))?)
}

fn uuid(service: u128) -> String {
    let hex = format!("{service:032x}");
    format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    )
}

// BlueZ waits for NewConnection to return before replying to ConnectProfile.
// The zbus executor runs these methods while the device worker waits. Never
// block the executor on the worker or keep a second owner of the RFCOMM fd.
struct Profile {
    owner: String,
    device: OwnedObjectPath,
    deliver: Option<mpsc::Sender<Arc<Stream>>>,
    active: Weak<Stream>,
}

impl Profile {
    fn check(&self, header: &Header<'_>, device: &ObjectPath<'_>) -> fdo::Result<()> {
        if header.sender().map(|s| s.as_str()) != Some(self.owner.as_str())
            || device.as_str() != self.device.as_str()
        {
            return Err(fdo::Error::AccessDenied("Unexpected BlueZ peer".into()));
        }
        Ok(())
    }

    fn stop(&mut self) {
        self.deliver = None;
        if let Some(stream) = self.active.upgrade() {
            stream.shutdown();
        }
    }
}

#[zbus::interface(name = "org.bluez.Profile1")]
impl Profile {
    fn new_connection(
        &mut self,
        #[zbus(header)] header: Header<'_>,
        device: ObjectPath<'_>,
        fd: OwnedFd,
        _properties: HashMap<String, OwnedValue>,
    ) -> fdo::Result<()> {
        self.check(&header, &device)?;
        let stream = Arc::new(
            Stream::new(fd.into())
                .map_err(|_| fdo::Error::InvalidArgs("Expected an RFCOMM stream".into()))?,
        );
        let deliver = self
            .deliver
            .take()
            .ok_or_else(|| fdo::Error::Failed("No pending connection".into()))?;
        self.active = Arc::downgrade(&stream);
        deliver
            .send(stream)
            .map_err(|_| fdo::Error::Failed("Connection cancelled".into()))
    }

    fn request_disconnection(
        &mut self,
        #[zbus(header)] header: Header<'_>,
        device: ObjectPath<'_>,
    ) -> fdo::Result<()> {
        self.check(&header, &device)?;
        self.stop();
        Ok(())
    }

    fn release(&mut self, #[zbus(header)] header: Header<'_>) {
        if header.sender().is_some_and(|s| s.as_str() == self.owner) {
            self.stop();
        }
    }
}

struct Registration(Connection);

// D-Bus's per-method timeout would restart on every InProgress retry. Give
// the entire profile attempt one deadline, even when BlueZ stops replying.
fn before<T>(
    deadline: Instant,
    operation: impl Future<Output = zbus::Result<T>>,
) -> zbus::Result<T> {
    async_io::block_on(futures_lite::future::or(operation, async {
        async_io::Timer::at(deadline).await;
        Err(io::Error::from(io::ErrorKind::TimedOut).into())
    }))
}

impl Drop for Registration {
    fn drop(&mut self) {
        // Never use Device1.Disconnect: that would tear down audio as well.
        // Closing this private connection also removes the profile if the
        // daemon vanishes before it can acknowledge UnregisterProfile.
        let _ = before(
            Instant::now() + Duration::from_millis(250),
            self.0.inner().call_method(
                Some(BLUEZ),
                "/org/bluez",
                Some(MANAGER),
                "UnregisterProfile",
                &(PROFILE,),
            ),
        );
    }
}

struct Rfcomm {
    stream: Arc<Stream>,
    _profile: Registration,
}

impl Read for Rfcomm {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.stream.as_ref().read(buf)
    }
}

impl Write for Rfcomm {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.stream.as_ref().write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Drop for Rfcomm {
    fn drop(&mut self) {
        self.stream.shutdown();
    }
}

fn error_name(error: &zbus::Error) -> &str {
    match error {
        zbus::Error::MethodError(name, ..) => name.as_str(),
        zbus::Error::InputOutput(e) if e.kind() == io::ErrorKind::TimedOut => "Timeout",
        _ => "D-Bus",
    }
}

// A fallback attempt would otherwise hide the primary service's failure.
// Log only service UUIDs and D-Bus error names, never device paths or payloads.
fn trace(uuid: &str, step: &str, status: &str) {
    if std::env::var_os("OBUDSMGR_BLUEZ_DEBUG").as_deref() == Some("1".as_ref()) {
        eprintln!("[BlueZ] {uuid} {step} {status}");
    }
}

fn connection_error(error: zbus::Error) -> io::Error {
    let message = match error_name(&error) {
        "Timeout" => "等待 BlueZ 连接超时，请确认耳机在线",
        "org.bluez.Error.NotAvailable" | "org.bluez.Error.NotSupported" => {
            "BlueZ 未找到耳机管理服务，请确认耳机已连接并支持经典蓝牙"
        }
        "org.bluez.Error.NotReady" => "蓝牙尚未就绪，请开启蓝牙并等待系统连上耳机",
        "org.bluez.Error.AlreadyConnected" => "耳机管理服务已连接，请先退出其他耳机管理程序",
        "org.freedesktop.DBus.Error.AccessDenied" | "org.bluez.Error.NotAuthorized" => {
            "无权连接蓝牙服务，请检查系统 D-Bus 权限"
        }
        _ => "BlueZ 无法建立 RFCOMM 连接，请确认耳机在线并退出其他耳机管理程序",
    };
    io::Error::other(message)
}

pub(super) fn connect(address: u64, service: u128, timeout: Duration) -> io::Result<Box<dyn Link>> {
    let deadline = Instant::now() + timeout;
    let bus = system_bus(timeout)?;
    let device = devices::target(&bus, address)?;
    let owner = bus
        .call_method(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            "GetNameOwner",
            &(BLUEZ,),
        )
        .and_then(|r| r.body().deserialize::<String>())
        .map_err(|_| io::Error::other("BlueZ 服务未运行，请先开启系统蓝牙"))?;
    let (deliver, incoming) = mpsc::channel();
    let profile = Profile {
        owner,
        device: device.clone(),
        deliver: Some(deliver),
        active: Weak::new(),
    };
    bus.object_server()
        .at(PROFILE, profile)
        .map_err(|_| io::Error::other("无法创建 BlueZ 连接回调"))?;

    // No fixed channel or PSM. Let BlueZ look up the full vendor UUID via SDP.
    let uuid = uuid(service);
    let options = HashMap::from([
        ("Role", Value::from("client")),
        ("AutoConnect", Value::from(false)),
        ("RequireAuthentication", Value::from(true)),
    ]);
    let remaining = || {
        deadline
            .checked_duration_since(Instant::now())
            .ok_or_else(|| io::Error::new(io::ErrorKind::TimedOut, "等待 BlueZ 连接超时"))
    };
    let args = (PROFILE, uuid.as_str(), options);
    let mut retries = 0;
    loop {
        remaining()?;
        let register = bus.inner().call_method(
            Some(BLUEZ),
            "/org/bluez",
            Some(MANAGER),
            "RegisterProfile",
            &args,
        );
        let Err(err) = before(deadline, register) else {
            break;
        };
        trace(&uuid, "RegisterProfile", error_name(&err));
        match error_name(&err) {
            "org.bluez.Error.AlreadyExists" | "org.bluez.Error.NotPermitted" => {
                // A just-disconnected worker may still be in its last read.
                if retries >= 4 {
                    return Err(io::Error::other(
                        "蓝牙管理服务已被占用，请退出其他管理器或测试工具",
                    ));
                }
                retries += 1;
                std::thread::sleep(remaining()?.min(Duration::from_millis(150)));
            }
            "org.freedesktop.DBus.Error.AccessDenied" => {
                return Err(io::Error::other("无权注册蓝牙服务，请检查系统 D-Bus 权限"));
            }
            _ => return Err(io::Error::other("BlueZ 注册耳机管理服务失败")),
        }
    }
    let registered = Registration(bus);
    trace(&uuid, "RegisterProfile", "OK");
    loop {
        remaining()?;
        match before(
            deadline,
            registered.0.inner().call_method(
                Some(BLUEZ),
                device.as_str(),
                Some("org.bluez.Device1"),
                "ConnectProfile",
                &(uuid.as_str(),),
            ),
        )
        .inspect_err(|err| trace(&uuid, "ConnectProfile", error_name(err)))
        {
            Ok(_) => break,
            Err(err) if error_name(&err) == "org.bluez.Error.InProgress" => {
                // An audio profile may still be connecting after the lid opens.
                std::thread::sleep(remaining()?.min(Duration::from_millis(250)));
            }
            Err(err) => return Err(connection_error(err)),
        }
    }
    let stream = incoming
        .recv_timeout(remaining()?)
        .map_err(|_| io::Error::other("BlueZ 未交付耳机管理连接，请重新连接"))?;
    trace(&uuid, "NewConnection", "OK");
    Ok(Box::new(Rfcomm {
        stream,
        _profile: registered,
    }))
}
