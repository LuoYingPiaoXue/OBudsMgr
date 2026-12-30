use super::{DeviceEntry, MainWindow, Preset, Reading, Tray};
use buds_session::{
    AncMode, AncStatus, Device, EarPosition, EqProfile, EqStatus, Level, Phase, State,
};
use chrono::{DateTime, Local};
use slint::ModelRc;
use std::collections::HashMap;

#[cfg(test)]
pub fn example(page: usize) -> State {
    use buds_session::{Battery, Placement};
    use std::time::SystemTime;

    let level = |percent, charging| Some(Level { percent, charging });
    let battery = match page % 3 {
        0 => Battery {
            left: level(86, false),
            right: level(92, false),
            case: level(64, true),
        },
        1 => Battery {
            left: level(80, false),
            right: level(75, false),
            case: None,
        },
        _ => Battery {
            left: level(12, true),
            right: level(38, true),
            case: level(14, false),
        },
    };
    State {
        devices: vec![Device {
            name: "OPPO Enco Free4（丹拿版）".into(),
            address: 1,
            connected: true,
        }],
        phase: Phase::Connected,
        product_id: Some(0x06c010),
        color_id: Some(3),
        anc: AncStatus::Ready(AncMode::Deep),
        gestures: super::gestures::example(),
        more: super::more::example(),
        more_status: buds_session::MoreStatus::Ready,
        eq: EqStatus::Ready(0),
        eq_profile: EqProfile::for_product(0x06c010)
            .unwrap()
            .with_firmware(Some(138)),
        battery,
        placement: match page % 3 {
            0 => Placement {
                left: Some(EarPosition::InEar),
                right: Some(EarPosition::InEar),
                lid_open: None,
            },
            1 => Placement {
                left: Some(EarPosition::InEar),
                right: Some(EarPosition::Out),
                lid_open: None,
            },
            _ => Placement {
                left: Some(EarPosition::InCase),
                right: Some(EarPosition::InCase),
                lid_open: Some(true),
            },
        },
        updated: Some(SystemTime::now()),
        active: Some(1),
        ..Default::default()
    }
}

#[derive(Default)]
pub struct Selection {
    pub selected: Option<u64>,
    pub all: bool,
    // RAM only, per paired address.
    strengths: HashMap<u64, AncMode>,
    displayed_profile: EqProfile,
}

fn related(device: &Device) -> bool {
    let name = device.name.to_lowercase();
    ["oppo", "enco", "oneplus", "realme", "一加", "真我"]
        .iter()
        .any(|prefix| name.contains(prefix))
}

impl Selection {
    fn remember_strength(&mut self, state: &State) -> Option<AncMode> {
        let key = state.active?;
        if state.phase != Phase::Connected {
            return None;
        }
        if let Some(level @ (AncMode::Light | AncMode::Medium | AncMode::Deep | AncMode::Smart)) =
            state.anc.confirmed()
        {
            self.strengths.insert(key, level);
        }
        self.strengths.get(&key).copied()
    }

    pub fn visible<'a>(&self, state: &'a State) -> Vec<&'a Device> {
        state
            .devices
            .iter()
            .filter(|d| {
                self.all
                    || related(d)
                    || Some(d.address) == state.active.or(state.waiting_for).or(self.selected)
            })
            .collect()
    }

    pub fn selected_device<'a>(&self, state: &'a State) -> Option<&'a Device> {
        let candidates = self.visible(state);
        let address = state.active.or(state.waiting_for).or(self.selected);
        candidates
            .iter()
            .copied()
            .find(|d| Some(d.address) == address)
            .or_else(|| {
                candidates
                    .into_iter()
                    .find(|d| state.waiting_for.is_none() && related(d))
            })
    }
}

fn reading(data: Option<Level>, position: &str) -> Reading {
    let charging = data.is_some_and(|level| level.charging);
    Reading {
        level: data.map_or(-1, |level| level.percent.into()),
        charging,
        in_ear: false,
        status: if charging { "充电中" } else { position }.into(),
    }
}

fn ear_reading(data: Option<Level>, position: Option<EarPosition>) -> Reading {
    let status = match position {
        Some(EarPosition::InCase) if data.is_some_and(|l| l.percent == 100) => "在盒已满",
        Some(EarPosition::InCase) => "已入盒",
        Some(EarPosition::Out) => "已取出",
        Some(EarPosition::InEar) => "已入耳",
        None => "",
    };
    // A wear event can precede the next battery poll. Don't keep showing
    // the previous charging badge on an earbud that has just been put on.
    let in_ear = position == Some(EarPosition::InEar);
    let mut value = reading(data, status);
    if in_ear {
        value.charging = false;
        value.in_ear = true;
        value.status = status.into();
    }
    value
}

fn mode_name(mode: AncMode) -> &'static str {
    match mode {
        AncMode::Off => "关闭",
        AncMode::Light => "轻度降噪",
        AncMode::Medium => "中度降噪",
        AncMode::Deep => "深度降噪",
        AncMode::Smart => "智能降噪",
        AncMode::Transparency => "通透",
        AncMode::Adaptive => "自适应",
    }
}

fn render_anc(ui: &MainWindow, state: &State) {
    let online = state.phase == Phase::Connected;
    let status = if online { state.anc } else { AncStatus::Idle };
    let (summary, detail) = match status {
        AncStatus::Idle if !online => ("未连接", "连接耳机后可读取当前降噪模式。"),
        AncStatus::Idle | AncStatus::Reading => ("读取中…", "正在确认耳机型号和当前模式。"),
        AncStatus::Applying(mode) => (mode_name(mode), "正在切换，等待耳机确认实际模式…"),
        AncStatus::Ready(mode) => (
            mode_name(mode),
            "选择模式即可切换，勾选标记以耳机返回的结果为准。",
        ),
        AncStatus::Unsupported => (
            "暂不支持",
            "目前仅支持 OPPO Enco Free4（丹拿版）的降噪控制。",
        ),
        AncStatus::Failed => ("读取失败", "未能识别当前模式，请点击“刷新模式”重试。"),
        AncStatus::Mismatch(actual) => (
            mode_name(actual),
            "未切换到目标档位，当前显示耳机实际返回的模式。",
        ),
        AncStatus::Unconfirmed => ("待确认", "没有收到有效的回读结果，请刷新模式确认。"),
    };
    // Keep the last confirmed selection on screen during readback. The target
    // only replaces it after confirmation, and the controls stay locked meanwhile.
    if !status.busy() {
        ui.set_anc_mode(status.confirmed().map_or(0, |m| m as i32));
    }
    ui.set_anc_busy(status.busy());
    ui.set_anc_summary(if matches!(status, AncStatus::Applying(_)) {
        format!("正在切换至{summary}").into()
    } else {
        summary.into()
    });
    ui.set_anc_hint(detail.into());
    ui.set_anc_warning(matches!(
        status,
        AncStatus::Failed | AncStatus::Mismatch(_) | AncStatus::Unconfirmed
    ));
}

// Display order in HeyMelody. The device uses the slot, never the list index.
const EQ_PRESETS: [(u8, &str); 6] = [
    (0, "至臻原音"),
    (1, "纯享人声"),
    (2, "澎湃低音"),
    (7, "活力动感"),
    (3, "丹拿特调"),
    (8, "丹拿人声"),
];

fn render_eq(ui: &MainWindow, state: &State, displayed: &mut EqProfile) {
    let online = state.phase == Phase::Connected;
    let status = if online { state.eq } else { EqStatus::Idle };
    let profile = if online {
        state.eq_profile
    } else {
        EqProfile::default()
    };
    // Preserve keyboard focus when battery or wearing events cause a redraw.
    if profile != *displayed {
        let presets: Vec<_> = EQ_PRESETS
            .into_iter()
            .filter(|(slot, _)| profile.allows(*slot))
            .map(|(slot, name)| Preset {
                slot: slot.into(),
                name: name.into(),
            })
            .collect();
        ui.set_eq_options(ModelRc::from(presets.as_slice()));
        *displayed = profile;
    }
    let label = |slot: u8| {
        EQ_PRESETS
            .into_iter()
            .find(|(id, _)| slot == *id && profile.allows(slot))
            .map(|(_, name)| name)
    };
    let warning = matches!(
        status,
        EqStatus::Failed | EqStatus::Mismatch(_) | EqStatus::Unconfirmed
    );
    let hint = match status {
        EqStatus::Idle if !online => "连接耳机后可查看当前的大师调音预设。",
        EqStatus::Idle | EqStatus::Reading => "正在读取耳机型号、固件和音效预设。",
        EqStatus::Applying(_) => "正在切换音效，等待耳机确认…",
        EqStatus::Unsupported => "目前仅支持 OPPO Enco Free4 系列的大师调音。",
        EqStatus::Failed => "未收到有效的音效预设，请点击「刷新音效」重试。",
        EqStatus::Mismatch(_) => "未切换到目标预设，当前显示耳机实际返回的音效。",
        EqStatus::Unconfirmed => "切换结果尚未确认，请点击「刷新音效」重新读取。",
        EqStatus::Ready(slot) if label(slot).is_none() => {
            "暂时无法识别当前预设的名称，已显示耳机返回的编号。"
        }
        EqStatus::Ready(_) => "点击预设即可切换。在欢律中调整后，可点击「刷新音效」同步。",
    };
    // Leave the verified preset visible while the device is acknowledging a request.
    if !status.busy() || !ui.get_eq_ready() {
        let slot = status.confirmed();
        let name = match slot {
            Some(id) => label(id).map_or_else(|| format!("预设 0x{id:02X}"), str::to_owned),
            None => match status {
                EqStatus::Idle if !online => "未连接",
                EqStatus::Unsupported => "暂不支持",
                EqStatus::Failed => "读取失败",
                EqStatus::Unconfirmed => "待确认",
                _ => "读取中…",
            }
            .into(),
        };
        ui.set_eq_slot(slot.map_or(-1, i32::from));
        ui.set_eq_ready(slot.is_some());
        ui.set_eq_name(name.into());
    }
    ui.set_eq_hint(hint.into());
    ui.set_eq_warning(warning);
    ui.set_eq_busy(status.busy());
}

fn display_name(device: &Device) -> &str {
    if device.name.is_empty() {
        "未命名蓝牙设备"
    } else {
        &device.name
    }
}

pub fn render(ui: &MainWindow, tray: Option<&Tray>, select: &mut Selection, state: &State) {
    ui.set_anc_strength(select.remember_strength(state).map_or(0, |m| m as i32));
    let paired = select.visible(state);
    let focus = select.selected_device(state);
    let online = state.phase == Phase::Connected;
    let entries: Vec<DeviceEntry> = paired
        .iter()
        .map(|d| DeviceEntry {
            name: display_name(d).into(),
            address: d.address_text().into(),
            online: d.connected,
        })
        .collect();
    ui.set_version(env!("CARGO_PKG_VERSION").into());
    ui.set_has_device(focus.is_some());
    super::product_art::render(ui, state, focus);
    ui.set_show_all(select.all);
    ui.set_devices(ModelRc::from(entries.as_slice()));
    ui.set_connected(online);
    render_anc(ui, state);
    render_eq(ui, state, &mut select.displayed_profile);
    super::gestures::render(ui, state);
    super::more::render(ui, state);
    super::find::render(ui, state);
    ui.set_can_settings(cfg!(windows));
    ui.set_connecting(state.phase == Phase::Connecting);
    ui.set_scanning(state.phase == Phase::Scanning);
    ui.set_failed(state.phase == Phase::Error);
    ui.set_refreshing(state.refreshing && online);
    let placement = if online {
        state.placement
    } else {
        Default::default()
    };
    ui.set_left(ear_reading(state.battery.left, placement.left));
    ui.set_right(ear_reading(state.battery.right, placement.right));
    ui.set_case_level(reading(
        state.battery.case,
        match placement.lid_open {
            Some(true) => "已开盖",
            Some(false) => "已合盖",
            None => "",
        },
    ));
    let status = match state.phase {
        Phase::Connected => "已连接",
        Phase::Connecting => "连接中",
        Phase::Idle if state.waiting_for.is_some() => "等待连接",
        Phase::Idle if focus.is_some() => "已配对",
        Phase::Idle => "未连接",
        Phase::Error => "连接不可用",
        Phase::Scanning => "正在刷新",
    };
    ui.set_status(status.into());
    let headline = match focus {
        Some(device) => display_name(device).into(),
        None if state.waiting_for.is_some() && !ui.get_last_device().is_empty() => {
            ui.get_last_device()
        }
        None => "连接你的耳机".into(),
    };
    ui.set_headline(headline);
    let subtitle = match (state.phase, focus) {
        (Phase::Scanning | Phase::Connecting, _) => state.detail.clone(),
        (Phase::Error, _) => "请检查系统蓝牙和耳机连接状态，然后重试。".into(),
        (Phase::Connected, Some(device)) => device.address_text(),
        (Phase::Idle, _) if state.waiting_for.is_some() => "等待耳机通过蓝牙连接到电脑".into(),
        (_, Some(device)) => {
            let detail = if device.connected {
                "系统蓝牙已连接"
            } else {
                "请确认耳机已开机"
            };
            format!("{}    ·    {detail}", device.address_text())
        }
        _ => "先在蓝牙设置中配对 OPPO 耳机，再刷新设备。".into(),
    };
    ui.set_subtitle(subtitle.into());
    let footer = match state.phase {
        Phase::Error => state.detail.as_str(),
        Phase::Connected if state.updated.is_none() => "耳机已响应，暂时没有可用的电量读数。",
        Phase::Connected if state.battery.case.is_none() => {
            "充电盒未上报电量。可将耳机放入盒内，开盖后刷新。"
        }
        Phase::Connected
            if [
                (state.battery.left, placement.left),
                (state.battery.right, placement.right),
            ]
            .iter()
            .any(|(level, docked)| {
                *docked == Some(EarPosition::InCase)
                    && level.is_some_and(|l| !l.charging && l.percent < 100)
            }) =>
        {
            "耳机已入盒。收到充电标志后，对应的耳机会显示“充电中”。"
        }
        Phase::Connected => "断开管理连接不会主动断开系统的蓝牙音频。",
        Phase::Connecting => "正在建立蓝牙控制连接并读取电量，请保持耳机在线。",
        Phase::Idle if state.waiting_for.is_some() => {
            "耳机连上电脑后会自动读取电量。也可以在设备列表中选择其他耳机。"
        }
        _ if focus.is_some() => "点击“连接耳机”读取电量。可在设备列表中选择其他耳机。",
        _ => "耳机改过名称？打开“设备列表”，选择“显示全部设备”。",
    };
    ui.set_footer(footer.into());
    let timestamp = state
        .updated
        .map(|t| {
            let at = DateTime::<Local>::from(t);
            format!("{} 更新", at.format("%H:%M:%S"))
        })
        .unwrap_or_default();
    ui.set_timestamp(timestamp.into());
    if let Some(tray) = tray {
        let fmt = |item: Reading| {
            let percent = if item.level < 0 {
                "—".into()
            } else {
                format!("{}%", item.level)
            };
            if item.status.is_empty() {
                percent
            } else {
                format!("{percent} {}", item.status)
            }
        };
        let title = if online {
            format!(
                "OBudsMgr  ·  左 {}   右 {}   盒 {}",
                fmt(ui.get_left()),
                fmt(ui.get_right()),
                fmt(ui.get_case_level())
            )
        } else {
            format!("OBudsMgr  ·  {status}")
        };
        tray.set_summary(title.into());
        tray.set_can_refresh(online && !state.refreshing);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confirmed_strength_is_private_to_each_device() {
        let mut selection = Selection::default();
        let mut live = example(0);
        assert_eq!(selection.remember_strength(&live), Some(AncMode::Deep));

        live.anc = AncStatus::Applying(AncMode::Smart);
        assert_eq!(selection.remember_strength(&live), Some(AncMode::Deep));
        live.anc = AncStatus::Mismatch(AncMode::Light);
        assert_eq!(selection.remember_strength(&live), Some(AncMode::Light));

        live.active = Some(2);
        live.anc = AncStatus::Ready(AncMode::Adaptive);
        assert_eq!(selection.remember_strength(&live), None);
        live.anc = AncStatus::Ready(AncMode::Smart);
        assert_eq!(selection.remember_strength(&live), Some(AncMode::Smart));
        live.phase = Phase::Idle;
        assert_eq!(selection.remember_strength(&live), None);

        live.phase = Phase::Connected;
        live.active = None;
        assert_eq!(selection.remember_strength(&live), None);
        live.active = Some(2);
        live.anc = AncStatus::Ready(AncMode::Off);
        assert_eq!(selection.remember_strength(&live), Some(AncMode::Smart));
        live.active = Some(1);
        assert_eq!(selection.remember_strength(&live), Some(AncMode::Light));
    }
}
