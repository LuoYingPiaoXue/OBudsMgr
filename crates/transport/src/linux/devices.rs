//! BlueZ's cached devices. Listing them never initiates discovery or pairing.
use crate::Device;
use std::{
    cmp::Reverse,
    collections::{BTreeMap, HashMap},
    io,
};
use zbus::{
    blocking::{Connection, fdo::ObjectManagerProxy},
    fdo::ManagedObjects,
    zvariant::{ObjectPath, OwnedObjectPath, OwnedValue},
};

struct Peer {
    device: Device,
    path: OwnedObjectPath,
    powered: bool,
}

impl Peer {
    // When several radios remember the same peer, use its live system link.
    // Break ties deterministically so a fresh snapshot finds the same path.
    fn rank(&self) -> (bool, bool, bool, Reverse<&str>) {
        (
            self.device.connected,
            self.powered,
            !self.device.name.is_empty(),
            Reverse(self.path.as_str()),
        )
    }
}

fn parse_address(text: &str) -> Option<u64> {
    let mut parts = text.split(':');
    let mut address = 0u64;
    for _ in 0..6 {
        let part = parts.next()?;
        if part.len() != 2 || !part.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        address = (address << 8) | u64::from(u8::from_str_radix(part, 16).ok()?);
    }
    (parts.next().is_none() && address != 0).then_some(address)
}

fn flag(properties: &HashMap<String, OwnedValue>, key: &str) -> bool {
    properties.get(key).and_then(|v| bool::try_from(v).ok()) == Some(true)
}

fn collect(objects: &ManagedObjects) -> BTreeMap<u64, Peer> {
    let mut peers = BTreeMap::<u64, Peer>::new();
    for (path, interfaces) in objects {
        let Some(props) = interfaces.get("org.bluez.Device1") else {
            continue;
        };
        if !flag(props, "Paired") {
            continue;
        }
        let text = |key: &str| props.get(key).and_then(|v| <&str>::try_from(v).ok());
        let Some(address) = text("Address").and_then(parse_address) else {
            continue;
        };
        // Prefer the advertised model over a custom alias for model detection.
        let name = ["Name", "Alias"]
            .into_iter()
            .filter_map(text)
            .map(str::trim)
            .find(|name| !name.is_empty())
            .unwrap_or_default();
        let powered = props
            .get("Adapter")
            .and_then(|v| <&ObjectPath>::try_from(v).ok())
            .and_then(|path| objects.get(path))
            .and_then(|interfaces| interfaces.get("org.bluez.Adapter1"))
            .is_some_and(|adapter| flag(adapter, "Powered"));
        let peer = Peer {
            device: Device {
                address,
                name: name.to_owned(),
                connected: flag(props, "Connected"),
            },
            path: path.clone(),
            powered,
        };
        if peers
            .get(&address)
            .is_none_or(|old| peer.rank() > old.rank())
        {
            peers.insert(address, peer);
        }
    }
    peers
}

fn list_error(err: zbus::fdo::Error) -> io::Error {
    use io::ErrorKind;
    use zbus::fdo::Error;

    // D-Bus details can include object paths containing Bluetooth addresses.
    match err {
        Error::ServiceUnknown(_) | Error::NameHasNoOwner(_) => {
            io::Error::new(ErrorKind::NotFound, "未找到 BlueZ，请检查系统蓝牙服务")
        }
        Error::AccessDenied(_) | Error::AuthFailed(_) => {
            io::Error::new(ErrorKind::PermissionDenied, "当前用户无权读取蓝牙设备列表")
        }
        Error::NoReply(_) | Error::Timeout(_) | Error::TimedOut(_) => {
            io::Error::new(ErrorKind::TimedOut, "读取 BlueZ 设备列表超时")
        }
        _ => io::Error::other("读取 BlueZ 已配对设备失败"),
    }
}

fn snapshot(bus: &Connection) -> io::Result<BTreeMap<u64, Peer>> {
    let manager = ObjectManagerProxy::new(bus, "org.bluez", "/")
        .map_err(|_| io::Error::other("无法访问 BlueZ 设备管理器"))?;
    let objects = manager.get_managed_objects().map_err(list_error)?;
    Ok(collect(&objects))
}

pub(super) fn paired(bus: &Connection) -> io::Result<Vec<Device>> {
    Ok(snapshot(bus)?
        .into_values()
        .map(|peer| peer.device)
        .collect())
}

pub(super) fn target(bus: &Connection, address: u64) -> io::Result<OwnedObjectPath> {
    snapshot(bus)?
        .remove(&address)
        .map(|peer| peer.path)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "未找到耳机，请先在系统蓝牙设置中配对",
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use zbus::{names::OwnedInterfaceName, zvariant::Str};

    const ADDRESS: &str = "01:2a:0B:CD:ef:FF";

    #[test]
    fn access_errors_do_not_include_device_details() {
        let err = list_error(zbus::fdo::Error::AccessDenied(ADDRESS.into()));
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        assert!(!err.to_string().contains(ADDRESS));
    }

    fn peer(
        objects: &mut ManagedObjects,
        path: &str,
        address: &str,
        paired: bool,
        connected: bool,
    ) {
        let props = HashMap::from([
            ("Address".into(), Str::from(address).into()),
            ("Paired".into(), paired.into()),
            ("Connected".into(), connected.into()),
            ("Alias".into(), Str::from("Alias").into()),
        ]);
        objects.insert(
            OwnedObjectPath::try_from(path).unwrap(),
            HashMap::from([(
                OwnedInterfaceName::try_from("org.bluez.Device1").unwrap(),
                props,
            )]),
        );
    }

    #[test]
    fn accepts_only_complete_nonzero_addresses() {
        assert_eq!(parse_address(ADDRESS), Some(0x012a_0bcd_efff));
        for bad in [
            "00:00:00:00:00:00",
            "AA:BB:CC:DD:EE",
            "AA:BB:CC:DD:EE:+1",
            "AA:BB:CC:DD:EE:FF:",
            "0:1:2:3:4:5",
        ] {
            assert_eq!(parse_address(bad), None);
        }
    }

    #[test]
    fn keeps_paired_offline_devices_and_ignores_unpaired_and_invalid_entries() {
        let mut objects = ManagedObjects::new();
        peer(&mut objects, "/offline", ADDRESS, true, false);
        peer(&mut objects, "/unknown", "00:00:00:00:00:01", false, true);
        peer(&mut objects, "/invalid", "invalid", true, true);
        let peers = collect(&objects);
        assert_eq!(peers.len(), 1);
        let device = &peers[&0x012a_0bcd_efff].device;
        assert_eq!(device.name, "Alias");
        assert_eq!(device.address_text(), "01:2A:0B:CD:EF:FF");
        assert!(!device.connected);
    }

    #[test]
    fn selects_online_radio_and_prefers_model_name() {
        let mut objects = ManagedObjects::new();
        peer(&mut objects, "/hci0/dev", ADDRESS, true, false);
        peer(&mut objects, "/hci1/dev", ADDRESS, true, true);
        let path = OwnedObjectPath::try_from("/hci1/dev").unwrap();
        objects
            .get_mut(&path)
            .unwrap()
            .get_mut("org.bluez.Device1")
            .unwrap()
            .insert("Name".into(), Str::from("OPPO Enco Free4").into());
        let peers = collect(&objects);
        assert_eq!(peers.len(), 1);
        let peer = &peers[&0x012a_0bcd_efff];
        assert_eq!(peer.path, path);
        assert_eq!(peer.device.name, "OPPO Enco Free4");
        assert!(peer.device.connected);
    }
}
