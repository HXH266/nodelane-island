//! 商店只在裁剪区内订阅图片，下载、去重和完成通知交给 GPUI Asset。
use super::ui::{self, Colors, tile};
use async_lock::Semaphore;
use gpui::{App, Asset, Div, ObjectFit, Pixels, RenderImage, Window, img, prelude::*};
use gpui_component::ElementExt;
use island_core::prefs::{
    PluginIcon,
    store::{Item, Screenshot, StoreImage},
};
use island_http::{Cancellation, Network, sha256};
use std::{
    borrow::Cow,
    cell::RefCell,
    collections::HashMap,
    fs,
    hash::{Hash, Hasher},
    io::{Cursor, Read},
    path::PathBuf,
    rc::Rc,
    sync::Arc,
};

#[derive(Clone, Hash, PartialEq, Eq)]
struct Picture {
    image: Arc<StoreImage>,
    cache: Arc<PathBuf>,
    edge: Option<u32>,
}

impl Picture {
    fn bytes(&self, cancel: &Cancellation) -> Option<Cow<'_, [u8]>> {
        let asset = &self.image;
        let valid =
            |bytes: &[u8]| bytes.len() as u64 == asset.size && sha256(bytes) == asset.sha256;
        let cache = !self.cache.as_os_str().is_empty();
        let path = self.cache.join(&asset.sha256);
        let mut bytes = Vec::new();
        // 缓存也要复核，额外读一个字节以发现超长文件。
        if cache
            && let Ok(file) = fs::File::open(&path)
            && file.take(asset.size + 1).read_to_end(&mut bytes).is_ok()
            && valid(&bytes)
        {
            return Some(Cow::Owned(bytes));
        }
        let bytes = if let Some(local) = asset.local.as_deref() {
            Cow::Borrowed(local)
        } else {
            let url = gpui::http_client::Url::parse(asset.url.as_deref()?).ok()?;
            let request = Network::feed(&url).prepare(url.as_str(), asset.size).ok()?;
            Cow::Owned(request.send(Some(cancel)).ok()?.bytes().ok()?)
        };
        if !valid(&bytes) {
            return None;
        }
        if cache {
            let _ = fs::write(path, &bytes);
        }
        Some(bytes)
    }

    fn decode(&self, cancel: &Cancellation) -> Option<Arc<RenderImage>> {
        let mut image = image::ImageReader::new(Cursor::new(self.bytes(cancel)?))
            .with_guessed_format()
            .ok()?;
        let mut limits = image::Limits::default();
        limits.max_alloc = Some(StoreImage::MAX_ALLOC);
        image.limits(limits);
        let decoder = image.into_decoder().ok()?;
        let (width, height) = image::ImageDecoder::dimensions(&decoder);
        if !StoreImage::fits(width, height) {
            return None;
        }
        // 与预览共用 GPUI 直通 BGRA；只取静态首帧，图标按详情所需分辨率缩小。
        let mut image = image::DynamicImage::from_decoder(decoder).ok()?;
        if let Some(edge) = self.edge
            && width.max(height) > edge
        {
            image = image.thumbnail(edge, edge);
        }
        let mut pixels = image.into_rgba8();
        for pixel in pixels.pixels_mut() {
            pixel.0.swap(0, 2);
        }
        Some(Arc::new(RenderImage::new([image::Frame::new(pixels)])))
    }
}

struct Load {
    picture: Picture,
    stop: Cancellation,
}

type Loaded = Result<Arc<RenderImage>, ()>;

impl Hash for Load {
    fn hash<H: Hasher>(&self, state: &mut H) {
        // 取消信号只属于本次加载，不参与 GPUI 资源去重。
        self.picture.hash(state);
    }
}

impl Asset for Load {
    type Source = Arc<Self>;
    type Output = Loaded;

    fn load(
        source: Self::Source,
        _: &mut App,
    ) -> impl Future<Output = Self::Output> + Send + 'static {
        // GPUI 后台线程各自持有连接池，跨池限流。
        static SLOTS: Semaphore = Semaphore::new(island_http::MAX_CONNECTIONS);
        async move {
            let _slot = SLOTS.acquire().await;
            source.picture.decode(&source.stop).ok_or(())
        }
    }
}

struct Entry {
    load: Arc<Load>,
    visible: bool,
    result: Option<Loaded>,
}

impl Drop for Entry {
    fn drop(&mut self) {
        // 移除 GPUI 订阅只能取消等待中的任务；主动唤醒在途请求，给新视口让出名额。
        if self.result.is_none() {
            self.load.stop.cancel();
        }
    }
}

#[derive(Default, Clone)]
pub(super) struct StoreImages {
    entries: Rc<RefCell<HashMap<Picture, Entry>>>,
    cache: Arc<PathBuf>,
    edge: u32,
}

impl StoreImages {
    #[cfg(test)]
    pub fn screenshots_loaded(&self, count: usize) -> bool {
        let entries = self.entries.borrow();
        let mut shots = entries.iter().filter(|(key, _)| key.edge.is_none());
        // 关闭截图时也检查在途订阅，避免把尚未完成的请求算作零张。
        shots.clone().count() == count
            && shots.all(|(_, entry)| matches!(entry.result, Some(Ok(_))))
    }

    pub fn begin(&mut self, cache: &Arc<PathBuf>, w: &mut Window, cx: &mut App) {
        self.cache.clone_from(cache);
        self.edge = (f32::from(tile::ICON_DETAIL) * w.scale_factor()).ceil() as u32;
        for entry in self.entries.borrow_mut().values_mut() {
            entry.visible = false;
            if entry.result.is_none() {
                entry.result = w.use_asset::<Load>(&entry.load, cx);
            }
        }
    }

    pub fn icon(&self, c: Colors, item: &Item, size: Pixels) -> Div {
        let symbol = item.icon.as_deref().and_then(PluginIcon::parse);
        let tile =
            |im: Option<&Arc<RenderImage>>| ui::tile_icon(c, &item.id, symbol.as_ref(), im, size);
        match &item.image {
            Some(image) => self.display(image, Some(self.edge), |result| {
                tile(result.and_then(|r| r.as_ref().ok()))
            }),
            None => tile(None),
        }
    }

    pub fn screenshot(&self, c: Colors, shot: Option<&Screenshot>) -> Div {
        let stage = ui::row()
            .w_full()
            .flex_shrink_0()
            .justify_center()
            .rounded(ui::radius::ITEM)
            .overflow_hidden()
            .border(ui::stroke::LINE)
            .border_color(c.line)
            .bg(c.stage);
        let Some(shot) = shot else {
            return stage
                .child(ui::icon("\u{eb9f}").text_color(c.secondary))
                .child(ui::caption(c, "暂无截图"));
        };
        // 卡片与详情共用原图，显示尺寸只影响排版，不拆分下载和纹理。
        self.display(&shot.image, None, |result| match result {
            Some(Ok(im)) => stage.child(img(im.clone()).size_full().object_fit(ObjectFit::Contain)),
            Some(Err(())) => stage.child(ui::caption(c, "截图暂不可用")),
            None => stage.child(ui::caption(c, "正在加载截图…")),
        })
    }

    fn display(
        &self,
        image: &Arc<StoreImage>,
        edge: Option<u32>,
        draw: impl FnOnce(Option<&Loaded>) -> Div,
    ) -> Div {
        let key = Picture {
            image: image.clone(),
            cache: self.cache.clone(),
            edge,
        };
        let entries = self.entries.clone();
        let element = draw(entries.borrow().get(&key).and_then(|e| e.result.as_ref()));
        element.on_prepaint(move |bounds, w, cx| {
            if w.is_visible() && w.content_mask().bounds.intersects(&bounds) {
                entries
                    .borrow_mut()
                    .entry(key)
                    .or_insert_with_key(|key| {
                        let load = Arc::new(Load {
                            picture: key.clone(),
                            stop: Cancellation::default(),
                        });
                        let result = w.use_asset::<Load>(&load, cx);
                        Entry {
                            load,
                            result,
                            visible: true,
                        }
                    })
                    .visible = true;
            }
        })
    }

    // GPUI 默认保留资产到进程退出；翻页、关详情或最小化时释放离屏纹理和待加载订阅。
    pub fn finish(&self, w: &mut Window, cx: &mut App) {
        self.entries.borrow_mut().retain(|_, entry| {
            if entry.visible && w.is_visible() {
                return true;
            }
            cx.remove_asset::<Load>(&entry.load);
            if let Some(Ok(frame)) = &entry.result {
                let _ = w.drop_image(frame.clone());
            }
            false
        });
    }
}

#[test]
fn offline_cache_only_displays_the_signed_image() -> std::io::Result<()> {
    let cache = std::env::temp_dir().join(format!("island-pictures-{}", std::process::id()));
    fs::create_dir(&cache)?;
    let png = include_bytes!("../../qq.png");
    let mut picture = Picture {
        cache: Arc::new(cache),
        image: Arc::new(StoreImage {
            size: png.len() as u64,
            sha256: sha256(png),
            local: Some(png.as_slice().into()),
            url: None,
        }),
        edge: None,
    };
    let cancel = Cancellation::default();
    assert!(picture.decode(&cancel).is_some());
    Arc::make_mut(&mut picture.image).local = None;
    assert!(picture.decode(&cancel).is_some());
    // 内容仍是可解码的同长度 PNG，只有摘要不同。
    let another = sha256(b"another");
    fs::write(picture.cache.join(&another), png)?;
    Arc::make_mut(&mut picture.image).sha256 = another;
    assert!(picture.decode(&cancel).is_none());
    fs::remove_dir_all(picture.cache.as_path())
}
