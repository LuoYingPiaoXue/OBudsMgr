//! Prefer HeyMelody's model and color specific artwork, with a local name
//! lookup in the public OPPO catalogue for devices without a usable identity.
mod catalog;
mod fetch;
mod heymelody;
mod model;

use super::{ArtStyle, MainWindow};
use buds_session::{Device, EarPosition, Phase, State};
use fetch::Client;
use heymelody::Variant;
use slint::{ComponentHandle, Rgba8Pixel, SharedPixelBuffer};
use std::{env, path::PathBuf, sync::mpsc, thread};

const DIRECTORY: &str = "https://www.oppo.com/cn/headphones/";

fn model_name(product: Option<u32>, color: Option<u8>, name: &str) -> &str {
    let lower = name.to_ascii_lowercase();
    match (product, color) {
        (Some(0x06c010), None | Some(3)) => "OPPO Enco Free4（丹拿版）",
        (Some(0x068c10), Some(4)) => "OPPO Enco Free4 珠光白",
        (Some(0x068c10), Some(1)) => "OPPO Enco Free4 水漾蓝",
        // Never substitute a different color from the shop when the device
        // reported an exact variant with no verified equivalent there.
        (Some(_), Some(_)) => "",
        (Some(0x068c10), None) if name.contains("珠光白") => "OPPO Enco Free4 珠光白",
        (Some(0x068c10), None) => "OPPO Enco Free4",
        _ if lower.contains("enco") || lower.contains("oppo") => name,
        _ => "",
    }
}

pub fn render(ui: &MainWindow, state: &State, focus: Option<&Device>) {
    let connected = state.phase == Phase::Connected;
    let (product, color) = if connected {
        (
            state.product_id.or_else(|| state.eq_profile.product_id()),
            state.color_id,
        )
    } else {
        (None, None)
    };
    let name = model_name(
        product,
        color,
        focus.map_or("", |device| device.name.as_str()),
    );
    let docked = connected
        && state.placement.left == Some(EarPosition::InCase)
        && state.placement.right == Some(EarPosition::InCase);
    let product = product.map_or(-1, |p| p as i32);
    let color = color.map_or(-1, i32::from);
    let different_model = ui.get_art_model().as_str() != name;
    let different_id = ui.get_art_product() != product || ui.get_art_color() != color;
    if !different_model && !different_id && ui.get_docked() == docked {
        return;
    }
    if different_id {
        ui.set_model_ready(false);
        ui.set_model_image(Default::default());
    }
    // Keep a matching shop image visible as model and color replies arrive.
    // Empty names represent variants without a verified shop equivalent.
    if different_model || (different_id && name.is_empty()) {
        ui.set_art_style(ArtStyle::Fallback);
        ui.set_product_image(Default::default());
        ui.set_right_image(Default::default());
    }
    ui.set_art_model(name.into());
    ui.set_art_product(product);
    ui.set_art_color(color);
    ui.set_docked(docked);
    ui.invoke_load_photo();
}

type Pixels = SharedPixelBuffer<Rgba8Pixel>;

struct Photo {
    style: ArtStyle,
    main: Pixels,
    right: Option<Pixels>,
}

fn pixels(photo: image::DynamicImage) -> Pixels {
    let rgba = photo.into_rgba8();
    Pixels::clone_from_slice(rgba.as_raw(), rgba.width(), rgba.height())
}

impl Photo {
    fn single(style: ArtStyle, photo: image::DynamicImage) -> Self {
        Self {
            style,
            main: pixels(photo),
            right: None,
        }
    }

    fn earbuds(left: image::DynamicImage, right: image::DynamicImage) -> Self {
        Self {
            style: ArtStyle::Earbuds,
            main: pixels(left),
            right: Some(pixels(right)),
        }
    }
}

fn cache_dir() -> Option<PathBuf> {
    let base = if cfg!(windows) {
        PathBuf::from(env::var_os("LOCALAPPDATA")?)
    } else if cfg!(target_os = "macos") {
        PathBuf::from(env::var_os("HOME")?).join("Library/Caches")
    } else {
        env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))?
    };
    Some(base.join("OBudsMgr").join("art-v1"))
}

fn gallery(
    client: &Client,
    model: &str,
    shop: &str,
    docked: bool,
) -> Option<(ArtStyle, image::DynamicImage)> {
    let initial = client.html(shop)?;
    let sku = catalog::edition(&initial, model)?;
    let page = if sku == shop {
        initial
    } else {
        client.html(&sku)?
    };
    let src = if docked {
        catalog::case_photo(&page, model)
    } else {
        catalog::pair(&page, model)
    }?;
    let photo = client.image(&src)?;
    if photo.width() != 1440 || photo.height() != 1440 || !photo.color().has_alpha() {
        return Some((ArtStyle::Catalogue, photo));
    }
    if docked {
        return Some((ArtStyle::OpenCase, photo));
    }
    // Never split a changed photograph through the product itself.
    use image::GenericImageView;
    let split = (0..photo.height()).all(|y| photo.get_pixel(718, y).0[3] == 0);
    Some((
        if split {
            ArtStyle::Pair
        } else {
            ArtStyle::Catalogue
        },
        photo,
    ))
}

fn catalogue(client: &Client, model: &str, docked: bool) -> Option<Photo> {
    let catalogue = client.html(DIRECTORY)?;
    let entry = catalog::lookup(&catalogue, model)?;
    let detailed = entry
        .shop
        .as_deref()
        .filter(|_| {
            model
                .to_ascii_lowercase()
                .replace(' ', "")
                .contains("free4")
        })
        .and_then(|url| gallery(client, model, url, docked));
    let (style, photo) = match detailed {
        Some(found) => found,
        None => (ArtStyle::Catalogue, client.image(entry.image.as_deref()?)?),
    };
    Some(Photo::single(style, photo))
}

#[derive(PartialEq, Eq)]
struct Request {
    model: String,
    variant: Option<Variant>,
    docked: bool,
}

impl Request {
    fn current(ui: &MainWindow) -> Self {
        let variant = u32::try_from(ui.get_art_product())
            .ok()
            .zip(u8::try_from(ui.get_art_color()).ok())
            .map(|(product, color)| Variant { product, color });
        Self {
            model: ui.get_art_model().into(),
            variant,
            docked: ui.get_docked(),
        }
    }

    fn load(&self, client: &Client) -> Option<Photo> {
        self.variant
            .and_then(|id| id.load(client, self.docked))
            .or_else(|| {
                if self.model.is_empty() {
                    None
                } else {
                    catalogue(client, &self.model, self.docked)
                }
            })
    }

    fn apply(self, ui: &MainWindow, photo: Photo) {
        if self == Self::current(ui) {
            ui.set_product_image(slint::Image::from_rgba8(photo.main));
            ui.set_right_image(
                photo
                    .right
                    .map(slint::Image::from_rgba8)
                    .unwrap_or_default(),
            );
            ui.set_art_style(photo.style);
        }
    }
}

// Collapse changes while a download is pending. A response for the previous
// color or wearing state must not replace the current device's artwork.
pub fn install(ui: &MainWindow) {
    let models = model::install(ui);
    let (tx, rx) = mpsc::channel::<(Request, bool)>();
    let weak = ui.as_weak();
    let _ = thread::Builder::new()
        .name("oppo-photos".into())
        .spawn(move || {
            let client = Client::new(cache_dir());
            while let Ok(first) = rx.recv() {
                let (request, need_model) = rx.try_iter().last().unwrap_or(first);
                let id = request.variant;
                if let Some(photo) = request.load(&client) {
                    let _ = weak.upgrade_in_event_loop(move |ui| request.apply(&ui, photo));
                }
                if need_model {
                    let _ = models.send(model::Event::Select(id));
                }
            }
        });
    let weak = ui.as_weak();
    ui.on_load_photo(move || {
        let ui = weak.unwrap();
        let _ = tx.send((Request::current(&ui), !ui.get_model_ready()));
    });
}

#[cfg(test)]
pub fn install_test_cache(ui: &MainWindow) {
    if let Some(cache) = env::var_os("OBUDS_ART_TEST_CACHE") {
        let client = Client::offline(cache.into());
        let weak = ui.as_weak();
        ui.on_load_photo(move || {
            let ui = weak.unwrap();
            let request = Request::current(&ui);
            if let Some(photo) = request.load(&client) {
                request.apply(&ui, photo);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verified_product_takes_precedence_over_a_name() {
        assert_eq!(
            model_name(Some(0x068c10), None, "OPPO Enco Free4（丹拿版）"),
            "OPPO Enco Free4"
        );
        assert!(model_name(Some(0x06c010), Some(3), "renamed").contains("丹拿"));
        assert!(model_name(Some(0x068c10), Some(4), "水漾蓝").contains("珠光白"));
        assert!(model_name(Some(0x068c10), Some(1), "珠光白").contains("水漾蓝"));
        assert_eq!(model_name(Some(0x068c10), Some(8), "珠光白"), "");
        assert_eq!(model_name(None, None, "OPPO Enco Air4"), "OPPO Enco Air4");
        assert_eq!(model_name(None, None, "unrelated"), "");
    }

    pub(super) fn clients() -> (Client, Client) {
        let cache = env::var_os("OBUDS_ART_TEST_CACHE")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/test-official-art")
            });
        (Client::new(Some(cache.clone())), Client::offline(cache))
    }

    #[test]
    #[ignore = "live public EncoAPI metadata and HeyTap CDN, no Bluetooth connection"]
    fn heymelody_variants() {
        let (client, offline) = clients();
        let mut blue = None;
        for (product, color, expected) in [
            (0x06c010, 3, ArtStyle::Earbuds),
            (0x068c10, 1, ArtStyle::Earbuds),
            (0x068c10, 4, ArtStyle::Earbuds),
            (0x060410, 0, ArtStyle::Earbuds),
            (0x060810, 0, ArtStyle::Detail),
        ] {
            let id = Variant { product, color };
            let photo = id
                .load(&client, false)
                .unwrap_or_else(|| panic!("missing {id:?}"));
            assert_eq!(photo.style, expected, "{id:?}");
            assert_eq!(photo.right.is_some(), expected == ArtStyle::Earbuds);
            assert_eq!(id.load(&offline, true).unwrap().style, ArtStyle::Detail);
            assert_eq!(
                id.load(&offline, false).unwrap().main.as_bytes(),
                photo.main.as_bytes()
            );
            if product == 0x068c10 {
                if let Some(previous) = blue.as_deref() {
                    assert!(
                        photo.main.as_bytes() != previous,
                        "color variants must be distinct"
                    );
                } else {
                    blue = Some(photo.main.as_bytes().to_vec());
                }
            }
        }
    }

    #[test]
    #[ignore = "live public OPPO catalogue, no Bluetooth connection"]
    fn official_catalogue() {
        let (client, offline) = clients();
        for (name, docked, expected) in [
            ("OPPO Enco Free4（丹拿版）", false, ArtStyle::Pair),
            ("OPPO Enco Free4（丹拿版）", true, ArtStyle::OpenCase),
            ("OPPO Enco Free4", false, ArtStyle::Pair),
            ("OPPO Enco Free4 珠光白", false, ArtStyle::Pair),
            ("OPPO Enco Air4", false, ArtStyle::Catalogue),
        ] {
            let photo = catalogue(&client, name, docked)
                .unwrap_or_else(|| panic!("photo missing for {name}"));
            assert_eq!(photo.style, expected, "{name}");
            assert_eq!(
                catalogue(&offline, name, docked).map(|p| p.style),
                Some(expected)
            );
        }
    }
}
