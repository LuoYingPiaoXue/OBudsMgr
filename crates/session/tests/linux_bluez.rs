//! Exercise the real transport and session against a private D-Bus daemon.
//! A Unix socket pair stands in for the RFCOMM descriptor passed by bluetoothd.
#![cfg(target_os = "linux")]

use buds_protocol::request;
use buds_session::{Command, Phase, System, start};
use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Read, Write},
    os::unix::net::UnixStream,
    process::{Command as Process, Stdio},
    sync::{Arc, Mutex, mpsc},
    time::Duration,
};
use zbus::{
    blocking::connection::Builder,
    fdo,
    message::Header,
    zvariant::{Fd, ObjectPath, OwnedObjectPath, OwnedValue},
};

const DEVICE: &str = "/org/bluez/hci0/dev_01_02_03_04_05_06";
const SERVICE: &str = "00001107-d102-11e1-9b23-00025b00a5a5";
const LIMIT: Duration = Duration::from_secs(15);

#[derive(Clone)]
struct Fake {
    registration: Arc<Mutex<Option<OwnedObjectPath>>>,
    sockets: mpsc::Sender<UnixStream>,
    released: mpsc::Sender<()>,
}

#[zbus::interface(name = "org.bluez.ProfileManager1")]
impl Fake {
    fn register_profile(
        &self,
        path: OwnedObjectPath,
        uuid: &str,
        options: HashMap<String, OwnedValue>,
    ) -> fdo::Result<()> {
        assert_eq!(<&str>::try_from(&options["Role"]).unwrap(), "client");
        assert!(!bool::try_from(&options["AutoConnect"]).unwrap());
        assert!(bool::try_from(&options["RequireAuthentication"]).unwrap());
        assert!(!options.contains_key("Channel"));
        // Exercise cleanup and fallback to the second UUID.
        assert!(uuid == SERVICE || uuid == "0000079a-d102-11e1-9b23-00025b00a5a5");
        assert!(self.registration.lock().unwrap().replace(path).is_none());
        Ok(())
    }

    fn unregister_profile(&self, path: OwnedObjectPath) {
        assert_eq!(self.registration.lock().unwrap().take(), Some(path));
        self.released.send(()).unwrap();
    }
}

struct Headset(Fake);

#[zbus::interface(name = "org.bluez.Device1")]
impl Headset {
    #[zbus(property)]
    fn name(&self) -> &str {
        "OPPO Enco Free4"
    }
    #[zbus(property)]
    fn address(&self) -> &str {
        "01:02:03:04:05:06"
    }
    #[zbus(property)]
    fn paired(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn connected(&self) -> bool {
        true
    }

    async fn connect_profile(
        &self,
        uuid: &str,
        #[zbus(connection)] bus: &zbus::Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<()> {
        if uuid != SERVICE {
            return Err(fdo::Error::NotSupported("Try alternate UUID".into()));
        }
        let path = self.0.registration.lock().unwrap().clone().unwrap();
        let (client, peer) = UnixStream::pair().unwrap();
        self.0.sockets.send(peer).unwrap();
        bus.call_method(
            header.sender().cloned(),
            path,
            Some("org.bluez.Profile1"),
            "NewConnection",
            &(
                ObjectPath::try_from(DEVICE).unwrap(),
                Fd::from(&client),
                HashMap::<String, OwnedValue>::new(),
            ),
        )
        .await?;
        Ok(())
    }
}

#[test]
#[ignore = "requires dbus-daemon, runs on a private bus without Bluetooth hardware"]
fn private_bluez_battery() {
    // Only the child sees the bus override. Never modify a multithreaded
    // process's environment or claim org.bluez on the real system bus.
    if let Ok(address) = std::env::var("OBUDSMGR_PRIVATE_TEST_BUS") {
        assert_eq!(std::env::var("DBUS_SYSTEM_BUS_ADDRESS").unwrap(), address);
        return check_session(&address);
    }
    let mut daemon = Process::new("dbus-daemon")
        .args(["--session", "--nofork", "--nopidfile", "--print-address=1"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut address = String::new();
    BufReader::new(daemon.stdout.take().unwrap())
        .read_line(&mut address)
        .unwrap();
    let address = address.trim();
    assert!(address.starts_with("unix:"));
    let result = Process::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "private_bluez_battery",
            "--ignored",
            "--nocapture",
        ])
        .env("DBUS_SYSTEM_BUS_ADDRESS", address)
        .env("OBUDSMGR_PRIVATE_TEST_BUS", address)
        .status();
    let _ = daemon.kill();
    let _ = daemon.wait();
    assert!(result.unwrap().success());
}

fn check_session(address: &str) {
    let (sockets, peers) = mpsc::channel();
    let (released, done) = mpsc::channel();
    let fake = Fake {
        registration: Arc::default(),
        sockets,
        released,
    };
    let _bus = Builder::address(address)
        .unwrap()
        .serve_at("/", fdo::ObjectManager)
        .unwrap()
        .serve_at("/org/bluez", fake.clone())
        .unwrap()
        .serve_at(DEVICE, Headset(fake))
        .unwrap()
        .name("org.bluez")
        .unwrap()
        .build()
        .unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    runtime.block_on(async {
        let (commands, mut states) = start(System);
        tokio::time::timeout(LIMIT, states.changed())
            .await
            .unwrap()
            .unwrap();
        let listing = states.borrow_and_update().clone();
        assert_eq!(listing.phase, Phase::Idle, "{}", listing.detail);
        assert_eq!(listing.devices.len(), 1);
        assert_eq!(listing.devices[0].address, 0x0102_0304_0506);
        assert!(listing.devices[0].connected);
        commands
            .send(Command::Connect(listing.devices[0].address))
            .await
            .unwrap();
        let mut peer = tokio::task::spawn_blocking(move || peers.recv_timeout(LIMIT).unwrap())
            .await
            .unwrap();
        peer.set_read_timeout(Some(LIMIT)).unwrap();
        let mut query = [0; 9];
        let peer = tokio::task::spawn_blocking(move || {
            peer.read_exact(&mut query).unwrap();
            assert_eq!(query, [0xaa, 7, 0, 0, 6, 1, 0xf0, 0, 0]);
            let answer = request(0x8106, 0xf0, &[0, 3, 1, 81, 2, 0xda, 3, 0xbc]);
            peer.write_all(&answer[..5]).unwrap();
            peer.write_all(&answer[5..]).unwrap();
            peer
        })
        .await
        .unwrap();
        let state = tokio::time::timeout(
            LIMIT,
            states.wait_for(|s| matches!(s.phase, Phase::Error | Phase::Connected)),
        )
        .await
        .unwrap()
        .unwrap()
        .clone();
        assert_eq!(state.phase, Phase::Connected, "{}", state.detail);
        assert_eq!(state.battery.left.unwrap().percent, 81);
        assert_eq!(state.battery.right.unwrap().percent, 90);
        assert!(state.battery.right.unwrap().charging);
        assert_eq!(state.battery.case.unwrap().percent, 60);
        assert!(state.battery.case.unwrap().charging);
        commands.send(Command::Disconnect).await.unwrap();
        tokio::task::spawn_blocking(move || {
            done.recv_timeout(LIMIT).unwrap();
            done.recv_timeout(LIMIT).unwrap();
        })
        .await
        .unwrap();
        drop(peer);
        commands.send(Command::Shutdown).await.unwrap();
    });
}
