//! Read public catalogue metadata as data only. Never run the shop's scripts.
use serde_json::Value;
use std::collections::HashMap;

const STORE: &str = "https://www.opposhop.cn/cn/web/products/";
const MEDIA: &str = "https://msecfs.opposhop.cn/commons-media-picture/GOODS/";

pub(super) struct Entry {
    pub image: Option<String>,
    pub shop: Option<String>,
}

// Keep generation numbers and suffixes such as "i", "Pro" and "新声版" intact.
fn name(model: &str) -> (String, &'static str) {
    let text: String = model.chars().filter(|c| c.is_alphanumeric()).collect();
    let text = text.to_ascii_lowercase();
    let base = text.strip_prefix("oppo").unwrap_or(&text);
    for (suffix, color) in [
        ("丹拿版星瀚银", "silver"),
        ("丹拿版", "silver"),
        ("丹拿", "silver"),
        ("dynaudioedition", "silver"),
        ("dynaudio", "silver"),
        ("星瀚银", "silver"),
        ("水漾蓝", "blue"),
        ("珠光白", "white"),
        ("blue", "blue"),
        ("white", "white"),
        ("普通版", ""),
    ] {
        if let Some(model) = base.strip_suffix(suffix) {
            return (model.to_owned(), color);
        }
    }
    (base.to_owned(), "")
}

fn sku_url(id: &str) -> Option<String> {
    (!id.is_empty() && id.bytes().all(|c| c.is_ascii_digit())).then(|| format!("{STORE}{id}.html"))
}

pub(super) fn lookup(html: &str, model: &str) -> Option<Entry> {
    let json = html
        .split_once("window.pageDsl")?
        .1
        .trim_start()
        .strip_prefix('=')?;
    let page = serde_json::Deserializer::from_str(json)
        .into_iter::<Value>()
        .next()?
        .ok()?;
    let (key, color) = name(model);
    let product = page["byId"]
        .as_object()?
        .values()
        .filter(|c| c["type"] == "CmpProductList")
        .filter_map(|c| c["attr"]["productItem"].as_array())
        .flatten()
        .find(|p| p["productName"].as_str().is_some_and(|s| name(s).0 == key))?;
    let image = product["typeList"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v["imageUrl"].as_str())
        .map(|url| url.strip_prefix("https://www.oppo.com").unwrap_or(url))
        .filter(|url| url.starts_with("/content/dam/") && !url.contains(".."))
        .min_by_key(|url| !url.contains(color))
        .map(|path| format!("https://www.oppo.com{path}"));
    let shop = product["buyButtonLink"]
        .as_str()
        .and_then(|url| url.strip_prefix(STORE))
        .and_then(|url| url.split(['?', '#']).next()?.strip_suffix(".html"))
        .and_then(sku_url);
    Some(Entry { image, shop })
}

// Nuxt stores repeated strings in the arguments of an inline function. Its
// argument list is JSON-compatible; variable names vary on every publication.
struct Shop<'a> {
    data: &'a str,
    args: HashMap<&'a str, Value>,
}

impl<'a> Shop<'a> {
    fn parse(html: &'a str) -> Option<Self> {
        let script = html
            .split_once("window.__NUXT__=(function(")?
            .1
            .split_once("</script>")?
            .0;
        let (keys, body) = script.split_once("){")?;
        let (body, args) = body.rsplit_once("}(")?;
        let args = args.trim().strip_suffix("));")?;
        let args: Vec<Value> = serde_json::from_str(&format!("[{args}]")).ok()?;
        let keys = keys.split(',');
        if keys.clone().count() != args.len() {
            return None;
        }
        let data = body.split_once("resData:{")?.1;
        Some(Self {
            data,
            args: keys.zip(args).collect(),
        })
    }

    fn field<'s>(&'s self, record: &'s str, key: &str) -> Option<&'s str> {
        let token = record
            .trim()
            .trim_matches(['{', '}'])
            .split(',')
            .find_map(|s| s.strip_prefix(key)?.strip_prefix(':'))?;
        match self.args.get(token) {
            Some(value) => value.as_str(),
            None => Some(token.trim_matches('"')),
        }
    }

    fn sku(&self, model: &str) -> Option<&str> {
        let (base, color) = name(model);
        if base != "encofree4" || name(self.field(self.data, "goodsSpuName")?).0 != base {
            return None;
        }
        // Ignore SKU lists for bundled accessories.
        let variants = self
            .data
            .split_once("},attributesColorParams:")?
            .0
            .rsplit_once("skuItems:[")?
            .1
            .split_once(']')?
            .0;
        let wanted = match color {
            "silver" => "丹拿版 星瀚银",
            "white" => "珠光白",
            _ => "水漾蓝",
        };
        let row = variants
            .split("},{")
            .find(|row| self.field(row, "key1") == Some(wanted))?;
        self.field(row, "skuId")
    }
}

pub(super) fn edition(shop_html: &str, model: &str) -> Option<String> {
    sku_url(Shop::parse(shop_html)?.sku(model)?)
}

// Only the verified Free4 gallery uses the trailing open-case, closed-case,
// separate-buds triplet. Reject missing assets or another edition.
fn gallery(html: &str, model: &str, index: usize) -> Option<String> {
    let shop = Shop::parse(html)?;
    if shop.sku(model)? != shop.field(shop.data, "goodsSkuId")? {
        return None;
    }
    let rows = shop
        .data
        .split_once("galleryResource:[")?
        .1
        .split_once(']')?
        .0;
    let urls = rows
        .rsplit("},{")
        .take(3)
        .map(|row| {
            let url = shop.field(row, "url")?;
            let (base, size) = url.split_once('?')?;
            let file = base.strip_prefix(MEDIA)?.strip_suffix(".png")?;
            (!file.contains("..") && size.starts_with("_w_=1440&_h_=1440")).then_some(base)
        })
        .collect::<Option<Vec<_>>>()?;
    (urls.len() == 3).then(|| urls[index].to_owned())
}

pub(super) fn pair(shop_html: &str, model: &str) -> Option<String> {
    gallery(shop_html, model, 0)
}

pub(super) fn case_photo(shop_html: &str, model: &str) -> Option<String> {
    gallery(shop_html, model, 2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directory_preserves_model_suffix_and_strips_tracking() {
        let html = r#"window.pageDsl = {"byId":{"x":{"type":"CmpProductList","attr":{"productItem":[
          {"productName":"OPPO Enco Free40","typeList":[]},
          {"productName":"OPPO Enco Free4","buyButtonLink":"https://www.opposhop.cn/cn/web/products/17.html?tag=test",
           "typeList":[{"imageUrl":"/content/dam/blue.png"},{"imageUrl":"/content/dam/silver.png"}]}
        ]}}}};</script>"#;
        let entry = lookup(html, "Enco free 4（丹拿版）").unwrap();
        assert_eq!(entry.shop, sku_url("17"));
        assert!(entry.image.unwrap().ends_with("/silver.png"));
        assert!(lookup(html, "OPPO Enco Free4 Pro").is_none());
        assert!(lookup(html, "OPPO Enco Free").is_none());
    }

    #[test]
    fn follow_variant_references_and_reject_unverified_galleries() {
        let html = r#"window.__NUXT__=(function(a,b,$,d,e,f){return {resData:{
goodsSpuName:a,goodsSkuId:28,galleryResource:[{url:d},{url:e},{url:f}],
attributes:{skuItems:[{key1:b,skuId:"16"},{key1:$,skuId:"28"}]},attributesColorParams:[]}}}("OPPO Enco Free4","水漾蓝","丹拿版 星瀚银","@case.png?_w_=1440&_h_=1440","@lid.png?_w_=1440&_h_=1440","@pair.png?_w_=1440&_h_=1440"));</script>"#.replace('@', MEDIA);
        let silver = "OPPO Enco Free4 (Dynaudio)";
        assert_eq!(edition(&html, "Enco Free4"), sku_url("16"));
        assert_eq!(edition(&html, silver), sku_url("28"));
        assert_eq!(pair(&html, silver), Some(format!("{MEDIA}pair.png")));
        assert_eq!(case_photo(&html, silver), Some(format!("{MEDIA}case.png")));
        assert!(pair(&html, "Enco Free4").is_none());
        assert!(pair(&html, "Enco Free40").is_none());
        assert!(pair(&html.replace("pair.png", "pair.jpg"), silver).is_none());
        assert!(pair(&html.replace(MEDIA, "https://invalid.test/"), silver).is_none());
    }
}
