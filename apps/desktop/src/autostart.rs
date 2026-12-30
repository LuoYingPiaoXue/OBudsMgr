//! Windows sign-in registration. The user's Run entry is the source of truth.
use crate::MainWindow;
use slint::ComponentHandle;
use std::{path::Path, ptr};
use windows_sys::{
    Win32::{
        Foundation::{
            ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS,
            ERROR_UNSUPPORTED_TYPE,
        },
        System::Registry::{
            HKEY_CURRENT_USER, REG_SZ, RRF_NOEXPAND, RRF_RT_REG_SZ, RegDeleteKeyValueW,
            RegGetValueW, RegSetKeyValueW,
        },
    },
    core::w,
};

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const LIMIT: usize = 260;
const CONFLICT: &str = "已有其他程序使用同名启动项，未作更改";
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Entry {
    Absent,
    Current,
    OtherCopy,
}

fn command(exe: &Path) -> Result<String> {
    let path = exe.to_str().ok_or("无法识别当前程序路径")?;
    if !exe.is_absolute() || path.contains(['"', '\0']) {
        return Err("当前程序路径无效");
    }
    let command = format!(r#""{path}" --autostart"#);
    if command.encode_utf16().count() > LIMIT {
        return Err("启动命令过长，请将程序移至较短的路径");
    }
    Ok(command)
}

fn classify(value: &str, expected: &str) -> Result<Entry> {
    if value.eq_ignore_ascii_case(expected) {
        return Ok(Entry::Current);
    }
    // Only an explicit enable can redirect another copy's registration.
    let path = value
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix("\" --autostart"))
        .ok_or(CONFLICT)?;
    if !path.contains(['"', '\0'])
        && Path::new(path).is_absolute()
        && Path::new(path)
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.eq_ignore_ascii_case("OBudsMgr.exe"))
    {
        return Ok(Entry::OtherCopy);
    }
    Err(CONFLICT)
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain([0]).collect()
}

fn read(subkey: &str, expected: &str) -> Result<Entry> {
    let mut buffer = [0_u16; LIMIT + 1];
    let mut bytes = size_of_val(&buffer) as u32;
    // SAFETY: both names are NUL-terminated and bytes describes the live output buffer.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            wide(subkey).as_ptr(),
            w!("OBudsMgr"),
            RRF_RT_REG_SZ | RRF_NOEXPAND,
            ptr::null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    match status {
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(Entry::Absent),
        ERROR_MORE_DATA | ERROR_UNSUPPORTED_TYPE => Err(CONFLICT),
        ERROR_SUCCESS if bytes.is_multiple_of(2) => {
            let data = &buffer[..bytes as usize / 2];
            let text = String::from_utf16(data.strip_suffix(&[0]).ok_or(CONFLICT)?)
                .map_err(|_| CONFLICT)?;
            classify(&text, expected)
        }
        _ => Err("无法读取当前用户的启动项"),
    }
}

fn change(subkey: &str, expected: &str, enable: bool) -> Result<()> {
    let current = read(subkey, expected)?;
    if enable == (current == Entry::Current) {
        return Ok(());
    }
    let key = wide(subkey);
    // SAFETY: key and value names are NUL-terminated. For REG_SZ, the byte
    // count includes the command's terminating NUL. Never remove the Run key.
    let status = unsafe {
        if enable {
            let data = wide(expected);
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                w!("OBudsMgr"),
                REG_SZ,
                data.as_ptr().cast(),
                size_of_val(data.as_slice()) as u32,
            )
        } else {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), w!("OBudsMgr"))
        }
    };
    if status == ERROR_SUCCESS && (read(subkey, expected)? == Entry::Current) == enable {
        Ok(())
    } else {
        Err("无法更改开机自启，请检查启动项权限")
    }
}

fn refresh(ui: &MainWindow, request: Option<bool>) {
    let expected = std::env::current_exe()
        .map_err(|_| "无法获取当前程序路径")
        .and_then(|exe| command(&exe));
    let mut error = None;
    let result = expected.and_then(|expected| {
        if let Some(enable) = request {
            error = change(RUN, &expected, enable).err();
        }
        read(RUN, &expected)
    });
    ui.set_autostart_available(result.is_ok());
    ui.set_autostart(result == Ok(Entry::Current));
    let note = match result {
        Err(reason) => reason,
        Ok(Entry::OtherCopy) => error.unwrap_or("启动项指向其他副本，开启可改为当前程序"),
        Ok(_) => error.unwrap_or_default(),
    };
    ui.set_autostart_error(note.into());
}

pub fn bind(ui: &MainWindow) {
    refresh(ui, None);
    let weak = ui.as_weak();
    ui.on_set_autostart(move |enable| {
        if let Some(ui) = weak.upgrade() {
            refresh(&ui, Some(enable));
        }
    });
    let weak = ui.as_weak();
    ui.on_refresh_startup(move || {
        if let Some(ui) = weak.upgrade() {
            refresh(&ui, None);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Registry::{
        KEY_SET_VALUE, REG_CREATED_NEW_KEY, REG_OPTION_VOLATILE, RegCloseKey, RegCreateKeyExW,
        RegDeleteKeyW,
    };

    #[test]
    fn commands_quote_unicode_paths_and_guard_ownership() {
        let expected = command(Path::new(r"C:\我的 软件\OBudsMgr.exe")).unwrap();
        assert_eq!(expected, r#""C:\我的 软件\OBudsMgr.exe" --autostart"#);
        assert_eq!(classify(&expected, &expected), Ok(Entry::Current));
        assert_eq!(
            classify(r#""D:\old\obudsmgr.exe" --autostart"#, &expected),
            Ok(Entry::OtherCopy)
        );
        assert!(classify(r#""D:\old\other.exe" --autostart"#, &expected).is_err());
        assert!(classify(&format!("{expected} --other"), &expected).is_err());
        assert!(command(Path::new("OBudsMgr.exe")).is_err());
        assert!(command(Path::new(&format!(r"C:\{}\OBudsMgr.exe", "a".repeat(260)))).is_err());
    }

    #[test]
    fn isolated_registry_round_trip() {
        struct TempKey(String);
        impl Drop for TempKey {
            fn drop(&mut self) {
                // SAFETY: the guard owns only the unique test subkey created below.
                unsafe {
                    RegDeleteKeyW(HKEY_CURRENT_USER, wide(&self.0).as_ptr());
                }
            }
        }
        let name = format!(r"Software\OBudsMgr-Test-{}", std::process::id());
        let mut key = ptr::null_mut();
        let mut disposition = 0;
        // SAFETY: valid pointers and outputs, no custom security descriptor.
        unsafe {
            assert_eq!(
                RegCreateKeyExW(
                    HKEY_CURRENT_USER,
                    wide(&name).as_ptr(),
                    0,
                    ptr::null(),
                    REG_OPTION_VOLATILE,
                    KEY_SET_VALUE,
                    ptr::null(),
                    &mut key,
                    &mut disposition
                ),
                ERROR_SUCCESS
            );
            RegCloseKey(key);
        }
        assert_eq!(disposition, REG_CREATED_NEW_KEY);
        let guard = TempKey(name);
        let key = &guard.0;
        let current = command(Path::new(r"C:\测试 软件\OBudsMgr.exe")).unwrap();
        let moved = command(Path::new(r"D:\Moved\OBudsMgr.exe")).unwrap();
        assert_eq!(read(key, &current), Ok(Entry::Absent));
        change(key, &current, true).unwrap();
        assert_eq!(read(key, &current), Ok(Entry::Current));
        change(key, &moved, false).unwrap();
        assert_eq!(read(key, &moved), Ok(Entry::OtherCopy));
        change(key, &moved, true).unwrap();
        assert_eq!(read(key, &moved), Ok(Entry::Current));
        change(key, &moved, false).unwrap();
        assert_eq!(read(key, &moved), Ok(Entry::Absent));
    }
}
