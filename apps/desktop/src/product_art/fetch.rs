//! Blocking OPPO catalogue, image and model I/O for the artwork workers.
use image::{DynamicImage, ImageFormat, ImageReader, Limits};
use reqwest::{StatusCode, Url, blocking, redirect};
use std::{
    collections::hash_map::DefaultHasher,
    fs::{self, File},
    hash::{Hash, Hasher},
    io::{Cursor, Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};

const PAGE_TTL: Duration = Duration::from_secs(24 * 60 * 60);
const MAX_HTML: u64 = 2 * 1024 * 1024;
pub(super) const MAX_IMAGE: u64 = 8 * 1024 * 1024;
const INDEX: &str = "encoapi.tianli0.top";
const CDN: &str = "iot-earbuds-cn.heytapimage.com";
const MODEL_CDN: &str = "iot-heythings-cn.heytapimage.com";

fn allowed(url: &Url) -> bool {
    url.as_str().len() <= 2048
        && url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && matches!(
            url.host_str(),
            Some(
                "www.oppo.com"
                    | "www.opposhop.cn"
                    | "msecfs.opposhop.cn"
                    | "dsfs.oppo.com"
                    | INDEX
                    | CDN
                    | MODEL_CDN
            )
        )
}

fn redirect_allowed(from: &Url, to: &Url) -> bool {
    // Never follow the third-party index to a file mirror or vice versa.
    allowed(to)
        && (from.host_str() == to.host_str()
            || [from, to]
                .iter()
                .all(|u| !matches!(u.host_str(), Some(INDEX | CDN | MODEL_CDN))))
}

pub(super) fn bounded(reader: impl Read, limit: u64) -> Option<Vec<u8>> {
    // Cap the actual decompressed stream even when no Content-Length is sent.
    let mut bytes = Vec::new();
    reader.take(limit + 1).read_to_end(&mut bytes).ok()?;
    (!bytes.is_empty() && bytes.len() as u64 <= limit).then_some(bytes)
}

pub(super) fn decode_image(data: &[u8]) -> Option<DynamicImage> {
    let format = image::guess_format(data).ok()?;
    if !matches!(
        format,
        ImageFormat::Png | ImageFormat::WebP | ImageFormat::Jpeg
    ) {
        return None;
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(96 * 1024 * 1024);
    let mut reader = ImageReader::with_format(Cursor::new(data), format);
    reader.limits(limits);
    reader.decode().ok()
}

fn cache_file(dir: &Path, url: &Url, kind: &str) -> PathBuf {
    let mut key = DefaultHasher::new();
    url.as_str().hash(&mut key);
    dir.join(format!("{:016x}.{kind}", key.finish()))
}

fn store(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    // Never replace a usable cached copy with a partially written response.
    let tmp = path.with_added_extension(format!("{}.tmp", std::process::id()));
    let mut file = File::create_new(&tmp)?;
    let written = file.write_all(bytes);
    drop(file);
    let result = written.and_then(|()| fs::rename(&tmp, path));
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

pub(super) struct Client {
    http: Option<blocking::Client>,
    cache_dir: Option<PathBuf>,
}

impl Client {
    #[cfg(test)]
    pub(super) fn offline(path: PathBuf) -> Self {
        Self {
            http: None,
            cache_dir: Some(path),
        }
    }

    pub(super) fn new(cache_dir: Option<PathBuf>) -> Self {
        let http = blocking::Client::builder()
            .https_only(true)
            .referer(false)
            .redirect(redirect::Policy::custom(|attempt| {
                if attempt.previous().len() <= 3
                    && attempt
                        .previous()
                        .last()
                        .is_some_and(|from| redirect_allowed(from, attempt.url()))
                {
                    attempt.follow()
                } else {
                    attempt.stop()
                }
            }))
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(7))
            .build()
            .ok();
        Self { http, cache_dir }
    }

    pub(super) fn html(&self, url: &str) -> Option<String> {
        self.load(url, "page", MAX_HTML, Some(PAGE_TTL), |bytes| {
            let page = std::str::from_utf8(bytes).ok()?;
            (page.contains("<html") || page.contains("<HTML")).then(|| page.to_owned())
        })
    }

    pub(super) fn image(&self, url: &str) -> Option<DynamicImage> {
        self.load(url, "image", MAX_IMAGE, None, decode_image)
    }

    pub(super) fn load<T>(
        &self,
        url: &str,
        kind: &str,
        limit: u64,
        ttl: Option<Duration>,
        decode: impl Fn(&[u8]) -> Option<T>,
    ) -> Option<T> {
        if url.len() > 2048 {
            return None;
        }
        let mut url = Url::parse(url).ok().filter(allowed)?;
        url.set_fragment(None);
        let path = self
            .cache_dir
            .as_ref()
            .map(|dir| cache_file(dir, &url, kind));
        let mut stale = None;
        if let Some(path) = &path
            && let Ok(file) = File::open(path)
        {
            let age = file
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok());
            if let Some(value) = bounded(file, limit).and_then(|data| decode(&data)) {
                if ttl.is_none_or(|max| age.is_some_and(|a| a < max)) {
                    return Some(value);
                }
                stale = Some(value);
            }
        }
        let fetch = || {
            let model = url.host_str() == Some(MODEL_CDN);
            let mut request = self.http.as_ref()?.get(url);
            if model {
                request = request.timeout(Duration::from_secs(20));
            }
            let response = request.send().ok()?;
            if response.status() != StatusCode::OK
                || response.content_length().is_some_and(|n| n > limit)
            {
                return None;
            }
            let bytes = bounded(response, limit)?;
            let value = decode(&bytes)?;
            if let Some(path) = path {
                let _ = store(&path, &bytes);
            }
            Some(value)
        };
        fetch().or(stale)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_https_hosts_only() {
        for host in [
            INDEX,
            CDN,
            MODEL_CDN,
            "www.oppo.com",
            "www.opposhop.cn",
            "msecfs.opposhop.cn",
            "dsfs.oppo.com",
        ] {
            assert!(allowed(&Url::parse(&format!("https://{host}/a")).unwrap()));
        }
        for url in [
            "http://www.oppo.com/a",
            "https://www.oppo.com.example.org/a",
            "https://name:password@www.oppo.com/a",
            "https://www.oppo.com:8443/a",
            "https://iot-heythings-cn.heytapimage.com.example.org/model.zip",
        ] {
            assert!(!allowed(&Url::parse(url).unwrap()));
        }
        let index = Url::parse(&format!("https://{INDEX}/v1/models")).unwrap();
        let cdn = Url::parse(&format!("https://{CDN}/earbuds/")).unwrap();
        let model = Url::parse(&format!("https://{MODEL_CDN}/model.zip")).unwrap();
        assert!(!redirect_allowed(&index, &model));
        assert!(!redirect_allowed(&model, &cdn));
        assert!(!redirect_allowed(&model, &index));
        assert!(redirect_allowed(&model, &model));
        assert!(!redirect_allowed(&cdn, &index));
        assert!(!redirect_allowed(&index, &cdn));
        assert!(redirect_allowed(&cdn, &cdn));
    }

    #[test]
    fn limits_apply_to_cached_and_downloaded_content() {
        assert!(bounded(&b"1234"[..], 3).is_none());
        assert_eq!(bounded(&b"123"[..], 3).unwrap(), b"123");
        for format in [ImageFormat::Png, ImageFormat::WebP, ImageFormat::Jpeg] {
            let mut data = Cursor::new(Vec::new());
            DynamicImage::new_rgb8(12, 10)
                .write_to(&mut data, format)
                .unwrap();
            assert_eq!(decode_image(data.get_ref()).unwrap().width(), 12);
        }
        let mut data = Cursor::new(Vec::new());
        DynamicImage::new_rgb8(4097, 1)
            .write_to(&mut data, ImageFormat::Png)
            .unwrap();
        assert!(decode_image(data.get_ref()).is_none());
        assert!(decode_image(b"<svg/>").is_none());
        assert!(decode_image(b"\x89PNG\r\n\x1a\n").is_none());
    }

    #[test]
    fn old_catalogue_is_available_offline_and_keyed_by_url() {
        let dir = std::env::temp_dir().join(format!("obudsmgr-catalogue-{}", std::process::id()));
        let url = "https://www.oppo.com/cn/audio";
        let path = cache_file(&dir, &Url::parse(url).unwrap(), "page");
        store(&path, b"<html>old</html>").unwrap();
        File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH + PAGE_TTL)
            .unwrap();
        let client = Client {
            http: None,
            cache_dir: Some(dir.clone()),
        };
        assert_eq!(client.html(url).as_deref(), Some("<html>old</html>"));
        assert!(client.html("https://www.oppo.com/cn/products").is_none());
        assert!(client.image(url).is_none());
        fs::remove_file(path).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
