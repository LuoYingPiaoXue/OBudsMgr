//! Display the earbud-reported assignments, independently for each side.
//! The on-call group reuses gesture IDs with separate function codes.
use super::{GestureEdit, GestureOption, GestureRow, MainWindow};
use buds_session::{GestureChange, GestureMap, GestureStatus, Phase, State};
use slint::{ModelRc, SharedString};

#[cfg(test)]
pub fn example() -> GestureStatus {
    GestureStatus::Ready(GestureMap {
        normal: [[0, 6, 5, 8, 7, 0].map(Some); 2],
        calls: [[None, Some(29), Some(0), None, None, Some(28)]; 2],
        cycle: Some(6),
    })
}

fn action(code: Option<u8>) -> SharedString {
    let Some(code) = code else {
        return "未上报".into();
    };
    match code {
        0 => "未设置",
        1 => "播放 / 暂停",
        3 => "语音助手",
        5 => "上一首",
        6 => "下一首",
        7 => "调节音量",
        8 => "切换降噪",
        0x0a => "切换曲目",
        0x0b => "增大音量",
        0x0c => "减小音量",
        0x0d => "切换设备",
        0x11 => "游戏模式",
        0x19 => "AI 摘要",
        0x1c => "拒接",
        0x1d => "接听 / 挂断",
        _ => return format!("功能 0x{code:02X}").into(),
    }
    .into()
}

const MODES: [(u32, &str); 4] = [(2, "降噪"), (0x800, "自适应"), (4, "通透"), (1, "关闭")];

fn edit_for(
    side: u8,
    group: u8,
    act: u8,
    label: &str,
    code: Option<u8>,
    cycle: Option<u32>,
) -> GestureEdit {
    let Some(code) = code else {
        return GestureEdit::default();
    };
    let shared = group == 1 && act == 4 && code == 8;
    let mut choices = Vec::new();
    let initial = if shared {
        let Some(mask) = cycle.filter(|m| *m != 0 && *m & !0x807 == 0) else {
            return GestureEdit::default();
        };
        for (value, name) in MODES {
            choices.push(GestureOption {
                value: value as i32,
                name: name.into(),
                detail: Default::default(),
            });
        }
        mask as i32
    } else {
        let options = GestureChange::options(group, act);
        if !options.contains(&code) {
            return GestureEdit::default();
        }
        for &value in options {
            let name = match value {
                0 => "无".into(),
                7 => "音量调节".into(),
                10 => "歌曲切换".into(),
                28 => "拒接来电".into(),
                29 => "接听 / 挂断电话".into(),
                _ => action(Some(value)),
            };
            let detail = match value {
                7 => "上滑增大音量，下滑减小音量",
                10 => "上滑切换上一首，下滑切换下一首",
                _ => "",
            };
            choices.push(GestureOption {
                value: value.into(),
                name,
                detail: detail.into(),
            });
        }
        code.into()
    };
    let ear = if side == 1 { "左耳" } else { "右耳" };
    let title = if shared {
        "长按切换模式".into()
    } else {
        format!("{ear} · {label}").into()
    };
    GestureEdit {
        side: side.into(),
        group: group.into(),
        act: act.into(),
        title,
        initial,
        choices: ModelRc::from(choices.as_slice()),
        shared,
    }
}

pub fn change(edit: &GestureEdit, value: i32) -> Option<GestureChange> {
    if value == edit.initial {
        return None;
    }
    if edit.shared {
        return Some(GestureChange::Cycle(value.try_into().ok()?));
    }
    Some(GestureChange::Binding {
        side: edit.side.try_into().ok()?,
        group: edit.group.try_into().ok()?,
        action: edit.act.try_into().ok()?,
        function: value.try_into().ok()?,
    })
}

fn rows(map: &GestureMap, calls: bool) -> ModelRc<GestureRow> {
    let table = if calls { &map.calls } else { &map.normal };
    let group = if calls { 6 } else { 1 };
    let rows: Vec<_> = ["单击", "双击", "三击", "长按", "滑动", "超长按"]
        .into_iter()
        .enumerate()
        .filter(|(i, _)| !calls || table[0][*i].is_some() || table[1][*i].is_some())
        .map(|(i, label)| GestureRow {
            label: label.into(),
            left: action(table[0][i]),
            right: action(table[1][i]),
            left_edit: edit_for(1, group, i as u8 + 1, label, table[0][i], map.cycle),
            right_edit: edit_for(2, group, i as u8 + 1, label, table[1][i], map.cycle),
        })
        .collect();
    ModelRc::from(rows.as_slice())
}

fn cycle_hint(map: GestureMap) -> SharedString {
    if !map.normal.iter().flatten().any(|value| *value == Some(8)) {
        return "点击带箭头的手势可更改对应功能。".into();
    }
    let Some(mask) = map.cycle else {
        return "手势已读取，降噪切换范围未确认。可刷新手势重试。".into();
    };
    // This bitset names top-level stops, unlike the selected ANC mode.
    if mask & !0x807 != 0 {
        return format!("降噪切换范围含未知模式（0x{mask:X}）。").into();
    }
    let modes: Vec<_> = MODES
        .into_iter()
        .filter_map(|(bit, name)| (mask & bit != 0).then_some(name))
        .collect();
    format!("双耳长按共用切换范围　{}", modes.join("、")).into()
}

pub fn render(ui: &MainWindow, state: &State) {
    let status = if state.phase == Phase::Connected {
        state.gestures
    } else {
        GestureStatus::Idle
    };
    let (message, hint) = match status {
        GestureStatus::Idle if state.phase != Phase::Connected => {
            ("未连接", "连接耳机后可查看左右耳的触控设置。".into())
        }
        GestureStatus::Reading | GestureStatus::Idle => {
            ("读取中…", "正在读取左右耳的日常和通话手势。".into())
        }
        GestureStatus::Unsupported => (
            "暂不支持",
            "目前仅支持 OPPO Enco Free4 系列的手势查询。".into(),
        ),
        GestureStatus::Failed => (
            "读取失败",
            "没有收到有效的手势表，请点击「刷新手势」重试。".into(),
        ),
        GestureStatus::Unconfirmed => (
            "待确认",
            "没有收到有效回读，请刷新手势确认当前设置。".into(),
        ),
        GestureStatus::Ready(map) | GestureStatus::Mismatch(map) | GestureStatus::Applying(map) => {
            ui.set_gesture_normal(rows(&map, false));
            ui.set_gesture_calls(rows(&map, true));
            (
                "",
                if matches!(status, GestureStatus::Applying(_)) {
                    "正在保存，等待耳机回读确认…".into()
                } else if matches!(status, GestureStatus::Mismatch(_)) {
                    "手势与预期不一致，已显示耳机实际返回的设置。".into()
                } else {
                    cycle_hint(map)
                },
            )
        }
    };
    if !message.is_empty() {
        ui.set_gesture_normal(ModelRc::default());
        ui.set_gesture_calls(ModelRc::default());
    }
    ui.set_gesture_busy(status.busy());
    ui.set_gesture_warning(matches!(
        status,
        GestureStatus::Failed | GestureStatus::Unconfirmed | GestureStatus::Mismatch(_)
    ));
    ui.set_gesture_status(message.into());
    ui.set_gesture_hint(hint);
}

#[cfg(test)]
mod tests {
    use super::*;
    use slint::Model;

    #[test]
    fn distinguish_off_missing_and_unknown_with_different_sides() {
        let mut map = GestureMap::default();
        map.normal[0][1] = Some(5);
        map.normal[1][1] = Some(6);
        map.calls[0][1] = Some(0);
        map.calls[1][5] = Some(0xf1);
        let normal = rows(&map, false);
        let calls = rows(&map, true);
        assert_eq!(normal.row_data(1).unwrap().left, "上一首");
        assert_eq!(normal.row_data(1).unwrap().right, "下一首");
        assert_eq!(calls.row_count(), 2);
        assert_eq!(calls.row_data(0).unwrap().left, "未设置");
        assert_eq!(calls.row_data(0).unwrap().right, "未上报");
        assert_eq!(calls.row_data(1).unwrap().right, "功能 0xF1");
    }
}
