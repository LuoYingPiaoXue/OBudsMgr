//! Windows-specific tray anchoring and restoring a hidden instance.
use super::{MainWindow, TrayPanel, show_main};
use slint::{ComponentHandle, PhysicalPosition};
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::{ERROR_ALREADY_EXISTS, GetLastError, POINT, RECT, WAIT_OBJECT_0},
    Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint},
    System::Threading::{CreateEventW, INFINITE, SetEvent, WaitForSingleObject},
    UI::{
        HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
        Input::KeyboardAndMouse::GetDoubleClickTime,
        WindowsAndMessaging::GetCursorPos,
    },
};

pub(super) fn double_click_time() -> Duration {
    // SAFETY: no parameters or resources are required for this system metric.
    Duration::from_millis(unsafe { GetDoubleClickTime() }.into())
}

// Work area and cursor use physical pixels. An overflow icon can sit well
// above the taskbar. Anchor to the work edge rather than covering the icon.
fn anchor(work: RECT, cursor: Option<POINT>, scale: f32) -> PhysicalPosition {
    let px = |n: f32| (n * scale).round() as i32;
    let width = px(376.);
    let height = px(450.);
    let inset = px(10.);
    let left = work.left + inset;
    let top = work.top + inset;
    let right = (work.right - width - inset).max(left);
    let bottom = (work.bottom - height - inset).max(top);
    let mut pos = PhysicalPosition::new(right, bottom);
    if let Some(pt) = cursor {
        if pt.x < work.left || pt.x >= work.right {
            if pt.x < work.left {
                pos.x = left;
            }
            pos.y = (pt.y - height / 2).clamp(top, bottom);
        } else {
            if pt.y < work.top {
                pos.y = top;
            }
            pos.x = (pt.x - width / 2).clamp(left, right);
        }
    }
    pos
}

pub(super) fn position(panel: &TrayPanel, from_icon: bool) {
    let mut cursor = POINT::default();
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let mut x = 0;
    let mut y = 0;
    // SAFETY: these read-only functions write into the stack values above.
    // The monitor is a borrowed system handle, never retained or released.
    let scale = unsafe {
        if GetCursorPos(&mut cursor) == 0 {
            return;
        }
        let monitor = MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST);
        if monitor.is_null() || GetMonitorInfoW(monitor, &mut info) == 0 {
            return;
        }
        if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y) == 0 && x != 0 {
            x as f32 / 96.
        } else {
            panel.window().scale_factor()
        }
    };
    panel
        .window()
        .set_position(anchor(info.rcWork, from_icon.then_some(cursor), scale));
}

// Re-launching a hidden copy should show the existing connection. This
// auto-reset event carries no arguments and wakes no thread while idle.
pub(crate) fn wake_existing(ui: &MainWindow, at_login: bool) -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let mut hash = DefaultHasher::new();
    exe.hash(&mut hash);
    let name: Vec<u16> = format!("Local\\OBudsMgr-{:016x}\0", hash.finish())
        .encode_utf16()
        .collect();
    // SAFETY: name has a terminating NUL. The created handle has exactly one
    // owner and stays alive for the whole wait. Failure leaves the UI usable.
    let handle = unsafe {
        let raw = CreateEventW(std::ptr::null(), 0, 0, name.as_ptr());
        if raw.is_null() {
            return false;
        }
        let existed = GetLastError() == ERROR_ALREADY_EXISTS;
        let owned = OwnedHandle::from_raw_handle(raw);
        if existed {
            // A delayed Windows login task must not unhide a running copy.
            return at_login || SetEvent(raw) != 0;
        }
        owned
    };
    let window = ui.as_weak();
    let _ = std::thread::Builder::new()
        .name("tray-restore".into())
        .spawn(move || {
            // SAFETY: the worker owns this event until it leaves the loop.
            while unsafe { WaitForSingleObject(handle.as_raw_handle(), INFINITE) } == WAIT_OBJECT_0
            {
                if window
                    .upgrade_in_event_loop(|ui| show_main(&ui, None))
                    .is_err()
                {
                    break;
                }
            }
        });
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panel_tracks_work_area_and_dpi_on_secondary_monitors() {
        let work = RECT {
            left: -1920,
            top: 0,
            right: 0,
            bottom: 1032,
        };
        let p = anchor(work, Some(POINT { x: -40, y: 1050 }), 1.5);
        assert_eq!((p.x, p.y), (-579, 342));
        let p = anchor(work, Some(POINT { x: -1900, y: -10 }), 1.);
        assert_eq!((p.x, p.y), (-1910, 10));
        let p = anchor(work, Some(POINT { x: -1940, y: 500 }), 1.);
        assert_eq!((p.x, p.y), (-1910, 275));
    }
}
