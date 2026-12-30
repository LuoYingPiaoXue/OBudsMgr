//! Per-user appearance, tray and startup preferences.
use crate::{ThemeMode, TrayStyle};
use serde_json::{Value, json};
use std::{
    env,
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Preferences {
    pub theme: ThemeMode,
    pub animations: bool,
    pub tray_style: TrayStyle,
    pub close_to_tray: bool,
    pub start_hidden: bool,
    pub auto_connect: bool,
    pub last_device: Option<u64>,
    pub last_name: String,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            theme: ThemeMode::System,
            animations: true,
            tray_style: TrayStyle::Number,
            close_to_tray: true,
            start_hidden: false,
            auto_connect: false,
            last_device: None,
            last_name: String::new(),
        }
    }
}

// Only a valid Bluetooth address identifies a device. Its name is a display
// hint, bounded so even escaped JSON fits the configuration read limit.
fn remembered_device(address: Option<u64>, name: &str) -> (Option<u64>, &str) {
    let address = address.filter(|a| (1..=0xffff_ffff_ffff).contains(a));
    let name = if address.is_some() && name.len() <= 1024 {
        name
    } else {
        ""
    };
    (address, name)
}

fn config_dir() -> Option<PathBuf> {
    let absolute = |key| {
        env::var_os(key)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    let base = if cfg!(windows) {
        absolute("APPDATA")?
    } else if cfg!(target_os = "macos") {
        absolute("HOME")?.join("Library/Application Support")
    } else {
        absolute("XDG_CONFIG_HOME").or_else(|| absolute("HOME").map(|p| p.join(".config")))?
    };
    Some(base.join("OBudsMgr"))
}

impl Preferences {
    pub fn load() -> Self {
        config_dir()
            .and_then(|dir| File::open(dir.join("preferences.json")).ok())
            .map(|file| Self::read(file.take(16 * 1024)))
            .unwrap_or_default()
    }

    fn read(reader: impl Read) -> Self {
        let Ok(value) = serde_json::from_reader::<_, Value>(reader) else {
            return Self::default();
        };
        let (last_device, last_name) = remembered_device(
            value["last_device"].as_u64(),
            value["last_name"].as_str().unwrap_or_default(),
        );
        Self {
            theme: match value["theme"].as_str() {
                Some("light") => ThemeMode::Light,
                Some("dark") => ThemeMode::Dark,
                _ => ThemeMode::System,
            },
            animations: value["animations"].as_bool().unwrap_or(true),
            tray_style: match value["tray_style"].as_str() {
                Some("logo") => TrayStyle::Logo,
                Some("battery") => TrayStyle::Battery,
                Some("dual") => TrayStyle::Dual,
                _ => TrayStyle::Number,
            },
            close_to_tray: value["close_to_tray"].as_bool().unwrap_or(true),
            start_hidden: value["start_hidden"].as_bool().unwrap_or(false),
            auto_connect: value["auto_connect"].as_bool().unwrap_or(false),
            last_device,
            last_name: last_name.to_owned(),
        }
    }

    pub fn save(&self) -> io::Result<()> {
        let dir = config_dir().ok_or_else(|| io::Error::other("missing user config directory"))?;
        self.save_to(&dir)
    }

    fn save_to(&self, dir: &Path) -> io::Result<()> {
        let theme = match self.theme {
            ThemeMode::System => "system",
            ThemeMode::Light => "light",
            ThemeMode::Dark => "dark",
        };
        let tray_style = match self.tray_style {
            TrayStyle::Number => "number",
            TrayStyle::Logo => "logo",
            TrayStyle::Battery => "battery",
            TrayStyle::Dual => "dual",
        };
        let (last_device, last_name) = remembered_device(self.last_device, &self.last_name);
        let data = json!({
            "theme": theme,
            "animations": self.animations,
            "tray_style": tray_style,
            "close_to_tray": self.close_to_tray,
            "start_hidden": self.start_hidden,
            "auto_connect": self.auto_connect,
            "last_device": last_device,
            "last_name": last_name,
        });
        fs::create_dir_all(dir)?;
        // Replace the previous settings only once the new file is complete.
        let path = dir.join("preferences.json");
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let temp = path.with_added_extension(format!("{}.{nonce}.tmp", std::process::id()));
        let mut file = File::create_new(&temp)?;
        let written = writeln!(file, "{data}").and_then(|()| file.sync_all());
        drop(file);
        let result = written.and_then(|()| fs::rename(&temp, &path));
        if result.is_err() {
            let _ = fs::remove_file(temp);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_settings_fall_back_independently() {
        assert_eq!(Preferences::read(&b"{"[..]), Preferences::default());
        let prefs = Preferences::read(&br#"{"theme":"future","animations":false}"#[..]);
        assert_eq!(prefs.theme, ThemeMode::System);
        assert!(!prefs.animations);
        let prefs = Preferences::read(&br#"{"theme":"dark","animations":"off"}"#[..]);
        assert_eq!(prefs.theme, ThemeMode::Dark);
        assert!(prefs.animations);
    }

    #[test]
    fn tray_preferences_accept_old_settings_and_invalid_fields() {
        let old = Preferences::read(&br#"{"theme":"dark","animations":false}"#[..]);
        assert_eq!(old.theme, ThemeMode::Dark);
        assert!(!old.animations);
        assert_eq!(old.tray_style, TrayStyle::Number);
        assert!(old.close_to_tray);

        let malformed = Preferences::read(&br#"{"tray_style":"future","close_to_tray":false}"#[..]);
        assert_eq!(malformed.tray_style, TrayStyle::Number);
        assert!(!malformed.close_to_tray);
        let malformed = Preferences::read(&br#"{"tray_style":"logo","close_to_tray":"bad"}"#[..]);
        assert_eq!(malformed.tray_style, TrayStyle::Logo);
        assert!(malformed.close_to_tray);
    }

    #[test]
    fn startup_preferences_default_to_off_and_validate_device_identity() {
        let old = Preferences::read(&br#"{"tray_style":"number","close_to_tray":true}"#[..]);
        assert!(!old.start_hidden && !old.auto_connect);
        assert!(old.last_device.is_none() && old.last_name.is_empty());
        for invalid in ["null", "0", "-1", "1.5", "281474976710656", r#""42""#] {
            let data = format!(
                r#"{{"start_hidden":"yes","auto_connect":1,"last_device":{invalid},"last_name":"OPPO"}}"#
            );
            assert_eq!(Preferences::read(data.as_bytes()), Preferences::default());
        }
        let unnamed = Preferences::read(&br#"{"last_device":1,"last_name":123}"#[..]);
        assert_eq!(unnamed.last_device, Some(1));
        assert!(unnamed.last_name.is_empty());
    }

    #[test]
    fn save_and_replace_preferences() -> io::Result<()> {
        let dir = env::temp_dir().join(format!("obudsmgr-preferences-{}", std::process::id()));
        fs::create_dir(&dir)?;
        let path = dir.join("preferences.json");
        for (theme, tray_style) in [
            (ThemeMode::Light, TrayStyle::Logo),
            (ThemeMode::Dark, TrayStyle::Battery),
            (ThemeMode::System, TrayStyle::Dual),
            (ThemeMode::System, TrayStyle::Number),
        ] {
            let prefs = Preferences {
                theme,
                animations: theme != ThemeMode::Dark,
                tray_style,
                close_to_tray: tray_style != TrayStyle::Dual,
                start_hidden: theme == ThemeMode::Dark,
                auto_connect: tray_style == TrayStyle::Dual,
                last_device: Some(0xffff_ffff_ffff),
                last_name: "OPPO Enco Free4（丹拿版）".into(),
            };
            prefs.save_to(&dir)?;
            assert_eq!(Preferences::read(File::open(&path)?), prefs);
        }
        let invalid = Preferences {
            last_device: Some(1 << 48),
            last_name: "Unpaired".into(),
            ..Preferences::default()
        };
        invalid.save_to(&dir)?;
        let value: Value = serde_json::from_reader(File::open(&path)?)?;
        assert!(value["last_device"].is_null());
        assert_eq!(value["last_name"], "");
        fs::remove_file(path)?;
        fs::remove_dir(dir)
    }
}
