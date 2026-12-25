use super::{
    Asset, Error, Files, ICON, MIB, README, Screenshot, Store, check_digest, files, https, sha256,
    text,
};
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits};
use island_core::prefs::store::StoreImage;
use serde::Deserialize;
use std::{
    io::{self, Cursor},
    path::Path,
};
use url::{Host, Url};

const MAX_SCREENSHOTS: usize = 16;
// 更新说明同时写入签名正文和 XML，给同一清单中的截图等资料留出空间。
const MAX_NOTES: usize = 16 * 1024;

fn screenshot(url: &str, alt: &str) -> Result<(), Error> {
    if alt.trim().is_empty() || alt.chars().any(char::is_control) {
        return Err(Error::Invalid("截图缺少有效替代文本"));
    }
    public_https_url(url)?;
    Ok(())
}

/// 清单和下载共用直链校验，保留 CDN 查询参数。仅检查 URL 中明写的主机。
pub fn public_https_url(value: &str) -> Result<Url, Error> {
    let invalid = || Error::Invalid("请使用无凭据、无片段的公开 HTTPS 直链");
    let url = https(value).ok_or_else(invalid)?;
    // URL 解析后再检查，覆盖短写、十六进制 IPv4 和 IPv4 映射地址。
    let public = match url.host().ok_or_else(invalid)? {
        Host::Domain(name) => {
            let name = name.trim_end_matches('.');
            name.contains('.')
                && ![".localhost", ".local", ".internal", ".lan", ".home.arpa"]
                    .iter()
                    .any(|suffix| name.ends_with(suffix))
        }
        Host::Ipv4(ip) => {
            !ip.is_private()
                && !ip.is_loopback()
                && !ip.is_link_local()
                && !ip.is_documentation()
                && !matches!(
                    ip.octets(),
                    [0 | 224.., ..] | [100, 64..=127, ..] | [198, 18 | 19, ..] | [192, 0, 0, _]
                )
        }
        Host::Ipv6(ip) => {
            let [first, second, ..] = ip.segments();
            (0x2000..0x4000).contains(&first)
                && !matches!((first, second), (0x2001, 0 | 0xdb8) | (0x2002, _))
        }
    };
    if !public {
        return Err(invalid());
    }
    Ok(url)
}

fn image(bytes: &[u8], icon: bool) -> Result<(), Error> {
    let format = image::guess_format(bytes)?;
    if icon && format != ImageFormat::Png {
        return Err(Error::Invalid("商店图标必须为 PNG"));
    }
    // 在分配完整像素缓冲区之前检查尺寸；只签入可解码的图片原始字节。
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = Limits::default();
    limits.max_alloc = Some(StoreImage::MAX_ALLOC);
    reader.limits(limits);
    let decoder = reader.into_decoder()?;
    let (w, h) = decoder.dimensions();
    if !StoreImage::fits(w, h) {
        return Err(Error::Invalid("商店图片像素数超限"));
    }
    DynamicImage::from_decoder(decoder)?;
    Ok(())
}

impl Store {
    pub(super) fn validate(&self) -> Result<(), Error> {
        if let Some(notes) = &self.release_notes
            && notes.len() > MAX_NOTES
        {
            return Err(Error::Invalid("更新说明超过 16 KiB"));
        }
        for (path, asset) in [(ICON, &self.icon), (README, &self.readme)] {
            if let Some(asset) = asset {
                if asset.path != path {
                    return Err(Error::Invalid("商店资料路径无效"));
                }
                check_digest(asset.size, &asset.sha256, MIB)?;
            }
        }
        if self.screenshots.len() > MAX_SCREENSHOTS {
            return Err(Error::Invalid("截图数量超限"));
        }
        for shot in &self.screenshots {
            screenshot(&shot.url, &shot.alt)?;
            check_digest(shot.size, &shot.sha256, StoreImage::MAX_SCREENSHOT)?;
        }
        Ok(())
    }

    pub(super) fn verify_files(&self, files: &Files) -> Result<(), Error> {
        for (path, asset) in [(ICON, &self.icon), (README, &self.readme)] {
            match (asset, files.get(path)) {
                (None, None) => {}
                (Some(asset), Some(bytes))
                    if asset.size == bytes.len() as u64 && asset.sha256 == sha256(bytes) => {}
                _ => return Err(Error::Invalid("商店资料与签名清单不符")),
            }
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Link {
    url: String,
    alt: String,
}

fn optional(path: &Path, limit: u64) -> Result<Option<Vec<u8>>, Error> {
    match files::read_file(path, limit) {
        Err(Error::Io(e)) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        result => result,
    }
}

pub(super) fn collect(
    dir: &Path,
    package: &mut Files,
    mut fetch: impl FnMut(&str) -> Result<Vec<u8>, String>,
) -> Result<Store, Error> {
    let mut store = Store::default();
    let _guard = match files::directory(dir) {
        Err(Error::Io(e)) if e.kind() == io::ErrorKind::NotFound => return Ok(store),
        result => result?,
    };
    if let Some(bytes) = optional(&dir.join("release-notes.md"), MAX_NOTES as u64)? {
        let notes = text(&bytes)?.trim_start_matches('\u{feff}').trim();
        store.release_notes = (!notes.is_empty()).then(|| notes.into());
    }
    for (path, slot) in [(ICON, &mut store.icon), (README, &mut store.readme)] {
        let file = dir.join(path.trim_start_matches("store/"));
        if let Some(bytes) = optional(&file, MIB)? {
            if path == ICON {
                image(&bytes, true)?;
            } else {
                text(&bytes)?;
            }
            *slot = Some(Asset {
                path: path.into(),
                size: bytes.len() as u64,
                sha256: sha256(&bytes),
            });
            package.insert(path.into(), bytes);
        }
    }
    if let Some(json) = optional(&dir.join("screenshots.json"), 64 * 1024)? {
        let links: Vec<Link> = serde_json::from_slice(&json)?;
        if links.len() > MAX_SCREENSHOTS {
            return Err(Error::Invalid("截图数量超限"));
        }
        for Link { url, alt } in links {
            screenshot(&url, &alt)?;
            let bytes = fetch(&url).map_err(Error::Fetch)?;
            if bytes.len() as u64 > StoreImage::MAX_SCREENSHOT {
                return Err(Error::Invalid("截图过大"));
            }
            image(&bytes, false)?;
            store.screenshots.push(Screenshot {
                url,
                alt,
                size: bytes.len() as u64,
                sha256: sha256(&bytes),
            });
        }
    }
    store.validate()?;
    Ok(store)
}
