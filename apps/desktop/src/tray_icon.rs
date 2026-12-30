//! Small, self-contained tray artwork. All paths use a 16 px grid, with
//! twice that resolution for high DPI. No system font metrics are involved.
use crate::{Reading, TrayStyle};
use slint::Image;

const LOW: u8 = 15;
const VIOLET: &str = "#6249ce";
const CHARGING: &str = "#087658";
const ALERT: &str = "#c73d22";

#[derive(Clone, Copy, Debug, PartialEq)]
struct Level {
    value: u8,
    charging: bool,
}

impl Level {
    fn from_reading(reading: &Reading) -> Option<Self> {
        (0..=100).contains(&reading.level).then_some(Self {
            value: reading.level as u8,
            charging: reading.charging,
        })
    }

    fn background(self) -> &'static str {
        if self.charging {
            CHARGING
        } else if self.value <= LOW {
            ALERT
        } else {
            VIOLET
        }
    }
}

fn lowest(buds: [Option<Level>; 2]) -> Option<Level> {
    // On a tie prefer the bud that is still draining.
    buds.into_iter()
        .flatten()
        .min_by_key(|b| (b.value, b.charging))
}

// Single-stroke numerals with wide counters so 6, 8 and 9 stay distinct
// after the Windows shell downsamples the icon.
fn number(value: u8) -> String {
    const DIGITS: [&str; 10] = [
        "M0 2Q0 0 2 0T4 2V6Q4 8 2 8T0 6Z",
        "M.3 1.7L2.4 0V8M.4 8H4",
        "M0 1.8Q.2 0 2 0Q4 0 4 2C4 4 0 5 0 8H4",
        "M0 .5Q.8 0 2 0Q4 0 4 2T2 4H1.3M2 4Q4 4 4 6T2 8Q.6 8 0 7.2",
        "M3.4 8V0L-.1 5.3H4.4",
        "M4 0H.3V3.7Q4 2.9 4 5.8Q4 8 2 8Q.7 8 0 7.3",
        "M3.7 .3Q0 -1 0 4V6Q0 8 2 8T4 6Q4 3.8 2 3.8T0 6",
        "M0 0H4L1 8",
        "M2 0Q4 0 4 2T2 4T0 2T2 0M2 4Q4 4 4 6T2 8T0 6T2 4",
        "M.3 7.7Q4 9 4 4V2Q4 0 2 0T0 2Q0 4.2 2 4.2T4 2",
    ];
    let digit = |x: f32, n: u8| {
        let path = DIGITS[usize::from(n)];
        format!("<path transform='translate({x} 4)' d='{path}'/>")
    };
    let shapes = match value {
        100 => "<path stroke-width='1.5' d='M1.2 5.4L2.5 4V12'/>
                <rect x='5' y='4' width='3.5' height='8' rx='1.7' stroke-width='1.5'/>
                <rect x='11' y='4' width='3.5' height='8' rx='1.7' stroke-width='1.5'/>"
            .to_owned(),
        0..=9 => digit(6., value),
        _ => digit(2.5, value / 10) + &digit(9.5, value % 10),
    };
    format!(
        "<g fill='none' stroke='white' stroke-width='1.8' stroke-linejoin='round' stroke-linecap='round'>{shapes}</g>"
    )
}

fn battery(level: Level) -> String {
    let width = f32::from(level.value) * 0.09;
    let bolt = if level.charging {
        "<path fill='white' stroke='#087658' stroke-width='.8' d='M8.2 .6 4.6 8.9H7L6 15.4 10.7 6.7H8.1Z'/>"
    } else {
        ""
    };
    format!(
        "<rect x='1.5' y='4' width='12' height='8' rx='1.5' fill='none' stroke='white' stroke-width='1.4'/>
         <rect x='14' y='6.5' width='1.5' height='3' rx='.5' fill='white'/>
         <rect x='3' y='5.5' width='{width}' height='5' rx='.5' fill='white'/>{bolt}"
    )
}

fn bar(x: u8, level: Option<Level>) -> String {
    let Some(level) = level else {
        return format!("<rect x='{x}' y='7' width='4' height='2' rx='.8' fill='#c5c6d4'/>");
    };
    let color = if level.charging {
        "#56e9ba"
    } else if level.value <= LOW {
        "#ff815f"
    } else {
        "#b6a7ff"
    };
    let height = (f32::from(level.value) * 0.12).max(1.);
    let top = 14. - height;
    format!(
        "<rect x='{x}' y='2' width='4' height='12' rx='1' fill='#52516e'/>
         <rect x='{x}' y='{top}' width='4' height='{height}' rx='.8' fill='{color}'/>"
    )
}

pub(super) fn render(
    mode: TrayStyle,
    online: bool,
    left: &Reading,
    right: &Reading,
    // The case is shown separately in the tooltip, never as the earbud charge.
    _case_level: &Reading,
) -> Option<Image> {
    if mode == TrayStyle::Logo {
        return None;
    }
    let buds = [left, right].map(Level::from_reading);
    let (background, content) = if !online {
        ("#626679", "<path d='M4 11V6a2 2 0 0 1 4 0v4a2 2 0 0 0 4 0V5' transform='rotate(20 8 8)' stroke='white' stroke-width='1.8' stroke-linecap='round' fill='none'/>".to_owned())
    } else if mode == TrayStyle::Dual {
        ("#232239", bar(3, buds[0]) + &bar(9, buds[1]))
    } else if let Some(level) = lowest(buds) {
        let content = if mode == TrayStyle::Number {
            number(level.value)
        } else {
            battery(level)
        };
        (level.background(), content)
    } else {
        (
            VIOLET,
            "<rect x='4' y='7' width='8' height='2' rx='1' fill='white'/>".to_owned(),
        )
    };
    let svg = format!(
        "<svg xmlns='http://www.w3.org/2000/svg' width='32' height='32' viewBox='0 0 16 16'>
        <rect width='16' height='16' rx='4' fill='{background}'/>{content}</svg>"
    );
    Image::load_from_svg_data(svg.as_bytes()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bud(level: i32, charging: bool) -> Reading {
        Reading {
            level,
            charging,
            ..Reading::default()
        }
    }

    #[test]
    fn missing_values_never_win_and_only_the_represented_bud_controls_color() {
        let status = |a, b| lowest([a, b].map(|r| Level::from_reading(&r)));
        assert_eq!(status(bud(-1, false), bud(101, true)), None);
        let only = status(bud(-1, true), bud(36, false)).unwrap();
        assert_eq!((only.value, only.background()), (36, VIOLET));
        assert_eq!(
            status(bud(0, true), bud(8, false)).unwrap().background(),
            CHARGING
        );
        assert_eq!(
            status(bud(15, true), bud(15, false)).unwrap().background(),
            ALERT
        );
        assert_eq!(
            status(bud(100, false), bud(16, false))
                .unwrap()
                .background(),
            VIOLET
        );
    }

    #[test]
    fn tray_images_are_transparent_outside_and_render_at_high_dpi() {
        let blank = bud(-1, false);
        assert!(render(TrayStyle::Logo, true, &blank, &blank, &blank).is_none());
        let samples = [
            (false, 73, 70, false),
            (true, -1, -1, false),
            (true, 0, 7, false),
            (true, 9, -1, false),
            (true, 15, 17, false),
            (true, 26, 66, true),
            (true, 34, 62, false),
            (true, 70, 81, false),
            (true, 89, 97, false),
            (true, 100, 100, false),
        ];
        let mut strip = image::RgbaImage::new(samples.len() as u32 * 36, 108);
        for (row, style) in [TrayStyle::Number, TrayStyle::Battery, TrayStyle::Dual]
            .into_iter()
            .enumerate()
        {
            for (col, (online, l, r, charging)) in samples.into_iter().enumerate() {
                let icon = render(
                    style,
                    online,
                    &bud(l, charging),
                    &bud(r, false),
                    &bud(1, true),
                )
                .unwrap();
                let data = icon.to_rgba8().unwrap();
                assert_eq!((data.width(), data.height()), (32, 32));
                assert_eq!(data.as_slice()[0].a, 0);
                assert_eq!(data.as_slice()[16 * 32 + 16].a, 255);
                let pixels = image::RgbaImage::from_raw(32, 32, data.as_bytes().to_vec()).unwrap();
                image::imageops::replace(
                    &mut strip,
                    &pixels,
                    (col * 36 + 2) as i64,
                    (row * 36 + 2) as i64,
                );
            }
        }
        if let Some(dest) = std::env::var_os("OBUDS_PREVIEWS") {
            strip
                .save(std::path::PathBuf::from(dest).join("tray-icons.png"))
                .unwrap();
        }
    }
}
