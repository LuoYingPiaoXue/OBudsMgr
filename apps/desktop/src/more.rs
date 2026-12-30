use super::{MainWindow, MoreData, MoreKey, PeerEntry};
use buds_session::{EarPosition, Feature, MoreChange, MoreStatus, Phase, State};
use slint::ModelRc;

#[cfg(test)]
pub fn example() -> buds_session::MoreSettings {
    use buds_session::{DualDevice, MoreSettings};
    MoreSettings {
        dual: Some(true),
        game: Some(false),
        smart_pause: Some(true),
        spatial: Some(false),
        golden: Some(false),
        hi_res: Some(false),
        volume: Some(6),
        firmware: [Some(138), Some(138), Some(105)],
        devices: Some(vec![
            DualDevice {
                name: "Windows PC".into(),
                local: true,
            },
            DualDevice {
                name: "Xiaomi 14".into(),
                local: false,
            },
        ]),
    }
}

pub fn change(key: MoreKey, value: i32) -> Option<MoreChange> {
    let feature = match key {
        MoreKey::Dual => Feature::Dual,
        MoreKey::SmartPause => Feature::SmartPause,
        MoreKey::Game => Feature::Game,
        MoreKey::Spatial => Feature::Spatial,
        MoreKey::Volume if (1..=10).contains(&value) => {
            return Some(MoreChange::Volume(value as u8));
        }
        _ => return None,
    };
    matches!(value, 0 | 1).then_some(MoreChange::Switch(feature, value == 1))
}

pub fn render(ui: &MainWindow, state: &State) {
    let online = state.phase == Phase::Connected;
    let status = if online {
        state.more_status
    } else {
        MoreStatus::Idle
    };
    let data = &state.more;
    let visible = status.can_edit() || matches!(status, MoreStatus::Applying(_));
    let message = match status {
        MoreStatus::Idle if !online => "连接耳机后可查看和更改设置",
        MoreStatus::Reading | MoreStatus::Idle => "正在读取耳机设置…",
        MoreStatus::Unsupported => "此设备暂不支持更多设置",
        MoreStatus::Failed => "读取失败，请刷新设置重试",
        MoreStatus::Unconfirmed => "尚未确认更改，请刷新设置",
        _ => "",
    };
    let hint = match status {
        MoreStatus::Applying(_) => "正在保存，等待耳机回读确认…",
        MoreStatus::Mismatch => "设置与预期不一致，已显示耳机实际返回的状态。",
        MoreStatus::Unconfirmed => "耳机未返回有效结果，未自动重试。",
        MoreStatus::Ready
            if data.volume.is_some()
                && [state.placement.left, state.placement.right]
                    .contains(&Some(EarPosition::InEar)) =>
        {
            "检测到耳机正在佩戴。调节音量时可能播放提示音，建议先摘下耳机。"
        }
        MoreStatus::Ready if data.spatial == Some(false) && data.hi_res != Some(false) => {
            "开启空间音效前，请确认高清音频已关闭。"
        }
        MoreStatus::Ready => "在其他设备上更改了设置？点击「刷新设置」即可同步。",
        _ => "",
    };
    ui.set_more_hint(hint.into());
    ui.set_more_warning(matches!(
        status,
        MoreStatus::Failed | MoreStatus::Unconfirmed | MoreStatus::Mismatch
    ));
    ui.set_more_busy(status.busy());
    ui.set_more_status(message.into());
    if !visible {
        ui.set_more_data(MoreData::default());
        ui.set_editing_more(MoreKey::None);
        return;
    }
    let peers = data
        .devices
        .as_deref()
        .unwrap_or_default()
        .iter()
        .take(2)
        .map(|d| PeerEntry {
            name: if d.name.is_empty() {
                "未命名设备".into()
            } else {
                d.name.as_str().into()
            },
            local: d.local,
        })
        .collect::<Vec<_>>();
    let version = if data.firmware.iter().all(Option::is_none) {
        "未上报".to_owned()
    } else {
        data.firmware
            .map(|v| v.map_or_else(|| "—".to_owned(), |n| n.to_string()))
            .join(".")
    };
    let flag = |value: Option<bool>| value.map_or(-1, i32::from);
    ui.set_more_data(MoreData {
        dual: flag(data.dual),
        pause: flag(data.smart_pause),
        game: flag(data.game),
        spatial: flag(data.spatial),
        spatial_allowed: data.spatial == Some(true) || data.hi_res == Some(false),
        golden: flag(data.golden),
        // Hold the selection while saving, then use the confirmed readback.
        volume: match status {
            MoreStatus::Applying(MoreChange::Volume(level)) => i32::from(level),
            _ => data.volume.map_or(-1, i32::from),
        },
        firmware: version.into(),
        peers_known: data.devices.is_some(),
        peers: ModelRc::from(peers.as_slice()),
    });
}
