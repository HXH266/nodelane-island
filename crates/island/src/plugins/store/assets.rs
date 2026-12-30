use super::release::Candidate;
use html5ever::{parse_document, tendril::TendrilSink};
use island::feed::Feed;
use island_core::prefs::store::{Screenshot, StoreImage};
use island_script::package;
use markup5ever_rcdom::{Handle, NodeData, RcDom};
use std::sync::Arc;

pub(super) fn icon(
    candidate: &Candidate,
    feed: Option<&Feed>,
    local: Option<&[u8]>,
) -> Option<Arc<StoreImage>> {
    let r = &candidate.package.release;
    let icon = r.store.icon.as_ref()?;
    Some(Arc::new(StoreImage {
        size: icon.size,
        sha256: icon.sha256.clone(),
        url: feed.and_then(|f| f.icon_url(&r.id, &r.version, candidate.listing()).ok()),
        local: local
            .and_then(|bytes| package::read_store(bytes, &candidate.package, &icon.path).ok())
            .map(Vec::into_boxed_slice),
    }))
}

pub(super) fn screenshots(
    candidate: &Candidate,
    feed: Option<&Feed>,
) -> impl Iterator<Item = Screenshot> {
    // 镜像只能按签名清单的顺序替换地址；离线时仅凭摘要查缓存。
    let listing = candidate.listing();
    let store = &candidate.package.release.store;
    store
        .screenshots
        .iter()
        .enumerate()
        .map(move |(i, shot)| Screenshot {
            alt: shot.alt.clone(),
            image: Arc::new(StoreImage {
                url: feed.map(|_| {
                    listing
                        .and_then(|r| r.screenshot_url(i))
                        .unwrap_or_else(|| shot.url.clone())
                }),
                size: shot.size,
                sha256: shot.sha256.clone(),
                local: None,
            }),
        })
}

pub(super) fn readme(
    candidate: &Candidate,
    feed: Option<&Feed>,
    local: Option<&[u8]>,
) -> Option<String> {
    let p = &candidate.package;
    let r = &p.release;
    let asset = r.store.readme.as_ref()?;
    let html = if let Some(bytes) = local {
        let md = package::read_store(bytes, p, &asset.path).ok()?;
        markdown::to_html(str::from_utf8(&md).ok()?)
    } else {
        feed?.readme(&r.id, &r.version).ok()??
    };
    plain_text(&html)
}

pub(super) fn release_notes(store: &package::Store) -> Option<String> {
    plain_text(&markdown::to_html(store.release_notes.as_deref()?))
}

fn plain_text(html: &str) -> Option<String> {
    // 只取静态正文，不执行 HTML、不打开内嵌链接或另发图片请求。
    fn append(node: &Handle, out: &mut String, depth: usize, mut prefix: &str) {
        if depth > 64 {
            return;
        }
        let mut block = false;
        match &node.data {
            NodeData::Text { contents } => {
                // 在正文换行处加标记，避免引用内的 <p> 和代码内的多行文本丢失样式。
                for line in contents.borrow().split_inclusive('\n') {
                    if (out.is_empty() || out.ends_with('\n')) && !line.trim().is_empty() {
                        out.push_str(prefix);
                    }
                    out.push_str(line);
                }
            }
            NodeData::Element { name, .. } => {
                let tag = name.local.as_ref();
                if matches!(
                    tag,
                    "head" | "script" | "style" | "template" | "iframe" | "svg"
                ) {
                    return;
                }
                block = matches!(
                    tag,
                    "br" | "div"
                        | "p"
                        | "pre"
                        | "blockquote"
                        | "li"
                        | "tr"
                        | "h1"
                        | "h2"
                        | "h3"
                        | "h4"
                        | "h5"
                        | "h6"
                );
                if block && !out.ends_with('\n') {
                    out.push('\n');
                }
                prefix = match tag {
                    "li" => "• ",
                    "blockquote" => "│ ",
                    "pre" => "    ",
                    "h1" | "h2" => "# ",
                    "h3" | "h4" | "h5" | "h6" => "### ",
                    _ => prefix,
                };
            }
            _ => {}
        }
        for child in node.children.borrow().iter() {
            append(child, out, depth + 1, prefix);
        }
        if block {
            out.push('\n');
        }
    }
    let dom = parse_document(RcDom::default(), Default::default()).one(html);
    let mut text = String::new();
    append(&dom.document, &mut text, 0, "");
    let text = text
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    (!text.is_empty()).then_some(text)
}

#[test]
fn description_is_static_and_preserves_lists() {
    assert_eq!(
        plain_text(
            "<h1>介绍</h1><script>bad()</script><img src='x'><h4>列表</h4><ul><li>A &amp; B</li><li><b>二</b></li></ul><blockquote><p>引用</p></blockquote><pre><code>a\n  b</code></pre>"
        ).as_deref(),
        Some("# 介绍\n### 列表\n• A & B\n• 二\n│ 引用\n    a\n      b")
    );
}
