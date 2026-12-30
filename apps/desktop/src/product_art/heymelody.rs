//! The public EncoAPI index supplies addresses and digests only. Read artwork
//! directly from the HeyTap CDN. Do not send a Bluetooth name or device ID.
use super::{
    ArtStyle, Photo,
    fetch::{Client, MAX_IMAGE, bounded, decode_image},
};
use image::DynamicImage;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{io::Cursor, time::Duration};
use zip::ZipArchive;

const INDEX: &str = "https://encoapi.tianli0.top/v1/models";
const CDN: &str = "https://iot-earbuds-cn.heytapimage.com/earbuds/";
const MODEL_CDN: &str =
    "https://iot-heythings-cn.heytapimage.com/heythings-static/admin-resource/generalFiles/";
const MANIFEST_TTL: Duration = Duration::from_secs(7 * 24 * 3600);
const MAX_PACKAGE: u64 = 16 * 1024 * 1024;
const MAX_MODEL_PACKAGE: u64 = 24 * 1024 * 1024;
const MAX_MODEL: u64 = 32 * 1024 * 1024;
const MAX_JSON: u64 = 512 * 1024;

type Archive<'a> = ZipArchive<Cursor<&'a [u8]>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Variant {
    pub product: u32,
    pub color: u8,
}

struct Package {
    url: String,
    sha256: [u8; 32],
}

struct Manifest {
    control: Option<Package>,
    model: Option<Package>,
}

impl Variant {
    fn manifest(self, bytes: &[u8]) -> Option<Manifest> {
        let data: Value = serde_json::from_slice(bytes).ok()?;
        let pid = format!("{:06X}", self.product);
        if data["available"] != true
            || !data["productId"].as_str()?.eq_ignore_ascii_case(&pid)
            || data["colorId"].as_u64()? != u64::from(self.color)
        {
            return None;
        }
        let packages = &data["packages"];
        let control = Package::parse(&packages["control"]).filter(|p| {
            p.url.strip_prefix(CDN).is_some_and(|file| {
                file.ends_with(&format!("-{pid}-{}-control.zip", self.color))
                    && file
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
            })
        });
        // Model URLs have opaque numeric filenames. Match the exact variant
        // above and accept only the observed HeyTap model storage directory.
        let model = Package::parse(&packages["model"]).filter(|p| {
            p.url
                .strip_prefix(MODEL_CDN)
                .and_then(|file| file.strip_suffix(".zip"))
                .is_some_and(|key| !key.is_empty() && key.bytes().all(|b| b.is_ascii_digit()))
        });
        (control.is_some() || model.is_some()).then_some(Manifest { control, model })
    }

    fn packages(self, client: &Client) -> Option<Manifest> {
        if self.product == 0 || self.product >= 0xff_ffff {
            return None;
        }
        let index = format!(
            "{INDEX}/{:06X}/resources?color={}",
            self.product, self.color
        );
        client.load(&index, "manifest", MAX_JSON, Some(MANIFEST_TTL), |data| {
            self.manifest(data)
        })
    }

    pub(super) fn load(self, client: &Client, docked: bool) -> Option<Photo> {
        let package = self.packages(client)?.control?;
        client.load(&package.url, "control", MAX_PACKAGE, None, |bytes| {
            package.read(bytes, docked)
        })
    }

    pub(super) fn model(self, client: &Client) -> Option<Vec<u8>> {
        let package = self.packages(client)?.model?;
        client.load(&package.url, "model", MAX_MODEL_PACKAGE, None, |bytes| {
            let (archive, res) = package.open(bytes)?;
            // A valid model package may contain only a rotating WebP. Cache
            // that result too, so reconnecting doesn't download it again.
            Some(read_model(archive, &res))
        })?
    }
}

impl Package {
    fn parse(entry: &Value) -> Option<Self> {
        let url = entry["url"].as_str()?;
        let digest = entry["sha256"].as_str()?;
        if digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let mut sha256 = [0; 32];
        for (i, byte) in sha256.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&digest[2 * i..2 * i + 2], 16).ok()?;
        }
        Some(Package {
            url: url.into(),
            sha256,
        })
    }

    fn open<'a>(&self, bytes: &'a [u8]) -> Option<(Archive<'a>, Value)> {
        if Sha256::digest(bytes).as_slice() != self.sha256 {
            return None;
        }
        let mut archive = ZipArchive::new(Cursor::new(bytes)).ok()?;
        if archive.len() > 1024 {
            return None;
        }
        let config = bounded(archive.by_name("config.json").ok()?, MAX_JSON)?;
        Some((archive, serde_json::from_slice(&config).ok()?))
    }

    fn read(&self, bytes: &[u8], docked: bool) -> Option<Photo> {
        let (mut archive, res) = self.open(bytes)?;
        // Only open the requested members in memory. No paths from the ZIP
        // ever reach the filesystem, and no scripts or animations are run.
        let mut read = |key: &str| -> Option<DynamicImage> {
            let path = resource_path(&res[key])?;
            let file = archive.by_name(path).ok()?;
            decode_image(&bounded(file, MAX_IMAGE)?)
        };
        if !docked
            && let Some(left) = read("leftImageRes")
            && let Some(right) = read("rightImageRes")
        {
            return Some(Photo::earbuds(left, right));
        }
        // Some earlier models (e.g. Enco W31) only have a complete product shot.
        let image = read("detailImageRes").or_else(|| read("boxImageRes"))?;
        Some(Photo::single(ArtStyle::Detail, image))
    }
}

fn resource_path(entry: &Value) -> Option<&str> {
    let path = entry["path"].as_str()?;
    (path.starts_with("res/") && !path.contains("..") && !path.contains('\\')).then_some(path)
}

fn read_model(mut archive: Archive<'_>, res: &Value) -> Option<Vec<u8>> {
    let path = resource_path(&res["model3D"])?;
    let bytes = bounded(archive.by_name(path).ok()?, MAX_MODEL)?;
    Some(glb_slice(path, &bytes)?.to_vec())
}

fn glb_slice<'a>(path: &str, bytes: &'a [u8]) -> Option<&'a [u8]> {
    let glb = if path.ends_with(".vfxms") {
        // The 40-byte VFXMS table holds five big-endian (offset, length)
        // pairs. The second references a GLB, separate from the light maps.
        let table = bytes.get(..40)?;
        let start = u32::from_be_bytes(table[8..12].try_into().ok()?) as usize;
        let size = u32::from_be_bytes(table[12..16].try_into().ok()?) as usize;
        if start < table.len() {
            return None;
        }
        bytes.get(start..start.checked_add(size)?)?
    } else if path.ends_with(".glb") {
        bytes
    } else {
        return None;
    };
    // GLB headers are little-endian. Do not scan for magic bytes if the
    // offsets, container version or declared length are inconsistent.
    if !glb.starts_with(b"glTF\x02\0\0\0")
        || u32::from_le_bytes(glb.get(8..12)?.try_into().ok()?) as usize != glb.len()
        || glb.get(16..20)? != b"JSON"
    {
        return None;
    }
    let json_len = u32::from_le_bytes(glb[12..16].try_into().ok()?) as usize;
    (json_len != 0 && json_len <= glb.len() - 20).then_some(glb)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allow_model_without_control_only_for_matching_variant_and_host() {
        let id = Variant {
            product: 0x06c010,
            color: 3,
        };
        let valid = serde_json::json!({
            "productId": "06C010", "colorId": 3, "available": true,
            "packages": { "model": {
                "url": format!("{MODEL_CDN}123.zip"), "sha256": "12".repeat(32)
            }}
        });
        let parse = |v: &Value| id.manifest(v.to_string().as_bytes());
        let result = parse(&valid).unwrap();
        assert!(result.control.is_none() && result.model.is_some());
        let mut bad = valid.clone();
        bad["colorId"] = 4.into();
        assert!(parse(&bad).is_none());
        for url in [
            format!("{MODEL_CDN}../123.zip"),
            format!("{MODEL_CDN}123.zip?redirect"),
            format!("{CDN}123.zip"),
            "https://example.com/123.zip".to_string(),
        ] {
            let mut bad = valid.clone();
            bad["packages"]["model"]["url"] = url.into();
            assert!(parse(&bad).is_none());
        }
    }

    #[test]
    fn read_declared_glb_only_and_reject_truncation() {
        let glb = b"glTF\x02\0\0\0\x18\0\0\0\x04\0\0\0JSON{}  ";
        let mut bytes = vec![0; 40];
        bytes[8..12].copy_from_slice(&40_u32.to_be_bytes());
        bytes[12..16].copy_from_slice(&(glb.len() as u32).to_be_bytes());
        bytes.extend_from_slice(glb);
        let end = bytes.len();
        bytes.extend_from_slice(b"lighting");
        let path = "res/raw/detail_model.vfxms";
        assert_eq!(glb_slice(path, &bytes), Some(glb.as_slice()));
        assert_eq!(glb_slice("res/a.glb", glb), Some(glb.as_slice()));
        assert!(glb_slice("res/a.webp", glb).is_none());
        for len in 0..end {
            assert!(glb_slice(path, &bytes[..len]).is_none());
        }
        for i in [8, 12, 40, 44, 48, 52, 56] {
            let mut bad = bytes.clone();
            bad[i] = 0xff;
            assert!(glb_slice(path, &bad).is_none());
        }
    }

    #[test]
    #[ignore = "live public EncoAPI metadata and HeyTap CDN, no Bluetooth connection"]
    fn heymelody_models() {
        use std::{env, path::PathBuf};
        let dir = env::var_os("OBUDS_ART_TEST_CACHE")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/test-official-art")
            });
        let client = Client::new(Some(dir.clone()));
        let offline = Client::offline(dir);
        for (product, color) in [(0x06c010, 3), (0x068c10, 1), (0x068c10, 4), (0x061410, 2)] {
            let id = Variant { product, color };
            let bytes = id
                .model(&client)
                .unwrap_or_else(|| panic!("missing model {id:?}"));
            assert!(bytes.starts_with(b"glTF"));
            assert!(id.model(&offline).unwrap() == bytes);
        }
    }

    #[test]
    fn verify_archive_before_reading_images_and_handle_missing_channels() {
        use std::io::Write;
        use zip::{ZipWriter, write::SimpleFileOptions};

        let mut png = Cursor::new(Vec::new());
        DynamicImage::new_rgba8(8, 16)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        let options = SimpleFileOptions::default();
        zip.start_file("config.json", options).unwrap();
        zip.write_all(
            br#"{
            "detailImageRes":{"path":"res/image/detail.png"},
            "leftImageRes":{"path":"res/image/left.png"},
            "rightImageRes":{"path":"res/image/missing.png"}
        }"#,
        )
        .unwrap();
        for path in ["res/image/detail.png", "res/image/left.png"] {
            zip.start_file(path, options).unwrap();
            zip.write_all(png.get_ref()).unwrap();
        }
        let bytes = zip.finish().unwrap().into_inner();
        let mut package = Package {
            url: String::new(),
            sha256: Sha256::digest(&bytes).into(),
        };
        let fallback = package.read(&bytes, false).unwrap();
        assert_eq!(fallback.style, ArtStyle::Detail);
        assert!(fallback.right.is_none());
        package.sha256[0] ^= 1;
        assert!(package.read(&bytes, false).is_none());
    }

    #[test]
    fn require_exact_source_product_and_color() {
        let id = Variant {
            product: 0x060410,
            color: 0,
        };
        let valid = format!(
            r#"{{"productId":"060410","colorId":0,"available":true,"packages":{{"control":{{"url":"{CDN}test-060410-0-control.zip","sha256":"{}"}}}}}}"#,
            "af".repeat(32)
        );
        let package = id.manifest(valid.as_bytes()).unwrap().control.unwrap();
        assert!(package.read(b"corrupt data", false).is_none());
        for bad in [
            valid.replace("true", "false"),
            valid.replace("\"060410\"", "\"060810\""),
            valid.replace(":0,", ":1,"),
            valid.replace("-060410-", "-060810-"),
            valid.replace("-0-control", "-1-control"),
            valid.replace("test-", "../test-"),
            valid.replace(CDN, "https://example.com/"),
            valid.replace(&"af".repeat(32), "00"),
        ] {
            assert!(id.manifest(bad.as_bytes()).is_none());
        }
    }
}
