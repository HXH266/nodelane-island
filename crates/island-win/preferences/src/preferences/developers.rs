//! 开发者介绍离线可用，贡献者只在打开分段时从原仓库加载。
use super::{panel::Panel, ui::*};
use async_lock::Semaphore;
use gpui::{prelude::*, *};
use gpui_component::{Icon, IconName, Sizable, button::ButtonVariants};
use island_http::Network;
use std::{io::Cursor, sync::Arc};

const PROJECT: &str = "Wy2926/nodelane-island";
const DEVELOPERS: [(&str, &str, &str); 2] = [
    (
        "Wy2926",
        "原作者 · 项目维护",
        "创建并维护 NodeLane Island，开发胶囊布局、渲染引擎和插件运行时，负责版本发布。",
    ),
    (
        "HXH266",
        "偏好界面 · 交互设计",
        "重整偏好首页分组与导航，拆分插件商店和已安装插件，优化通知分组、停靠示意图和托盘菜单。",
    ),
];

#[derive(serde::Deserialize)]
struct Contributor {
    login: String,
    id: u64,
    contributions: u64,
    #[serde(rename = "type")]
    kind: String,
}

fn parse_users(bytes: &[u8]) -> serde_json::Result<Vec<Contributor>> {
    let mut users: Vec<Contributor> = serde_json::from_slice(bytes)?;
    // 只为有效账号拼接 GitHub 主页，不使用响应里的任意外链。
    users.retain(|u| {
        u.kind == "User"
            && (1..=39).contains(&u.login.len())
            && u.login
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    });
    Ok(users)
}

#[derive(Default)]
pub(super) struct Developers {
    pub active: bool,
    users: Vec<Contributor>,
    page: usize,
    more: bool,
    loading: bool,
    pub failed: bool,
}

impl Developers {
    fn append(&mut self, users: Vec<Contributor>, more: bool) {
        // 两次请求之间排名可能变化，同一账号只保留一张卡片。
        let mut seen: std::collections::HashSet<_> = self.users.iter().map(|u| u.id).collect();
        self.users
            .extend(users.into_iter().filter(|u| seen.insert(u.id)));
        self.page += 1;
        self.more = more;
    }
}

fn fetch(page: usize) -> anyhow::Result<(Vec<Contributor>, bool)> {
    let url =
        format!("https://api.github.com/repos/{PROJECT}/contributors?per_page=12&page={page}");
    let response = Network::System
        .prepare(&url, 256 * 1024)?
        .user_agent(concat!("NodeLane-Island/", env!("CARGO_PKG_VERSION")))?
        .send(None)?;
    let more = response.headers().any(|(key, value)| {
        key.eq_ignore_ascii_case(b"link") && String::from_utf8_lossy(value).contains("rel=\"next\"")
    });
    Ok((parse_users(&response.bytes()?)?, more))
}

struct Avatar;

impl Asset for Avatar {
    type Source = u64;
    type Output = Option<Arc<RenderImage>>;

    fn load(id: u64, _: &mut App) -> impl Future<Output = Self::Output> + Send + 'static {
        static SLOTS: Semaphore = Semaphore::new(island_http::MAX_CONNECTIONS);
        async move {
            let _slot = SLOTS.acquire().await;
            let url = format!("https://avatars.githubusercontent.com/u/{id}?s=96&v=4");
            let bytes = Network::System.bytes(&url, 512 * 1024).ok()?;
            let mut reader = image::ImageReader::new(Cursor::new(bytes))
                .with_guessed_format()
                .ok()?;
            let mut limits = image::Limits::default();
            limits.max_image_width = Some(512);
            limits.max_image_height = Some(512);
            limits.max_alloc = Some(4 * 1024 * 1024);
            reader.limits(limits);
            let mut pixels = reader.decode().ok()?.into_rgba8();
            for pixel in pixels.pixels_mut() {
                pixel.0.swap(0, 2);
            }
            Some(Arc::new(RenderImage::new([image::Frame::new(pixels)])))
        }
    }
}

fn avatar(c: Colors, name: &str, image: Option<Arc<RenderImage>>, size: Pixels) -> Div {
    let circle = row()
        .size(size)
        .flex_shrink_0()
        .justify_center()
        .rounded_full()
        .overflow_hidden();
    if let Some(image) = image {
        return circle.child(img(image).size_full().rounded_full());
    }
    circle
        .bg(tint(c.accent))
        .text_color(c.accent)
        .child(heading(
            name.chars()
                .take(1)
                .collect::<String>()
                .to_ascii_uppercase(),
        ))
}

fn profile(c: Colors, name: &str, large: bool) -> gpui_base::Button {
    let url = format!("https://github.com/{name}");
    tile_link(
        c,
        key(("profile", large, name)),
        format!("打开 {name} 的 GitHub 主页"),
    )
    .on_click(move |_, _, cx| cx.open_url(&url))
}

impl Panel {
    fn load_contributors(&mut self, cx: &mut Context<Self>) {
        let wall = &mut self.developers;
        if wall.loading {
            return;
        }
        wall.loading = true;
        wall.failed = false;
        let page = wall.page + 1;
        let request = cx.background_executor().spawn(async move { fetch(page) });
        cx.spawn(async move |weak, cx| {
            let result = request.await;
            let _ = weak.update(cx, |p, cx| {
                let wall = &mut p.developers;
                wall.loading = false;
                match result {
                    Ok((users, more)) => wall.append(users, more),
                    Err(_) => wall.failed = true,
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn about_tabs(&self, cx: &Context<Self>) -> Div {
        selector(
            key("about-tabs"),
            vec!["概览".into(), "开发者".into()],
            usize::from(self.developers.active),
            cx.processor(|p, i: usize, _, cx| {
                p.developers.active = i == 1;
                p.scroll.set_offset(Default::default());
                if p.developers.active && p.developers.page == 0 && !p.developers.failed {
                    p.load_contributors(cx);
                }
                cx.notify();
            }),
        )
    }

    pub(super) fn developer_page(
        &self,
        width: Pixels,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let c = self.colors;
        let wall = &self.developers;
        let mut portrait = |u: &Contributor| w.use_asset::<Avatar>(&u.id, cx).flatten();
        let mut cards = div().grid().grid_cols(2).w_full().gap(space::MD);
        for (name, role, bio) in DEVELOPERS {
            let image = wall
                .users
                .iter()
                .find(|u| u.login.eq_ignore_ascii_case(name))
                .and_then(&mut portrait);
            let identity = row()
                .w_full()
                .gap(space::MD)
                .child(avatar(c, name, image, media::AVATAR))
                .child(
                    column()
                        .flex_1()
                        .gap(space::XXS)
                        .child(heading(format!("@{name}")))
                        .child(caption(c, role)),
                )
                .child(
                    Icon::new(IconName::ExternalLink)
                        .with_size(space::LG)
                        .text_color(c.secondary),
                );
            cards = cards.child(group(c).child(profile(c, name, true).child(identity).child(bio)));
        }

        let mut tiles = grid(width, layout::CONTRIBUTOR_MIN);
        for u in &wall.users {
            let link = profile(c, &u.login, false)
                .flex_row()
                .items_center()
                .py(space::MD)
                .child(avatar(c, &u.login, portrait(u), tile::ICON_COMPACT))
                .child(
                    column()
                        .flex_1()
                        .gap(space::XXS)
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .font_weight(typography::EMPHASIS)
                                .child(u.login.clone()),
                        )
                        .child(caption(c, format!("{} 次提交", u.contributions))),
                );
            tiles = tiles.child(group(c).child(link));
        }
        let header = row().justify_between().child(heading("贡献者墙")).child(
            button("contributors-source", format!("GitHub · {PROJECT}"))
                .ghost()
                .icon(IconName::ExternalLink)
                .on_click(|_, _, cx| {
                    cx.open_url(&format!("https://github.com/{PROJECT}/graphs/contributors"))
                }),
        );
        let mut list = column().gap(space::MD).child(header);
        if !wall.users.is_empty() {
            list = list.child(tiles);
        }
        if wall.loading {
            list = list.child(caption(c, "正在从 GitHub 加载贡献者…"));
        } else if wall.failed || wall.more {
            let action = button(
                "contributors-load",
                if wall.failed {
                    "重试"
                } else {
                    "加载更多"
                },
            )
            .on_click(cx.listener(|p, _, _, cx| p.load_contributors(cx)));
            list = list.child(
                row()
                    .when(wall.failed, |r| {
                        r.child(caption(c, "暂时无法从 GitHub 获取贡献者。"))
                    })
                    .child(action),
            );
        } else if wall.users.is_empty() {
            list = list.child(caption(c, "GitHub 暂无贡献者记录。"));
        }
        column().gap(space::SECTION).child(cards).child(list)
    }
}

#[cfg(test)]
mod tests {
    use super::{Developers, parse_users};

    #[test]
    fn overlapping_pages_keep_one_card_per_account() {
        let page = br#"[{"type":"User","login":"user","id":1,"contributions":1}]"#;
        let mut wall = Developers::default();
        wall.append(parse_users(page).unwrap(), true);
        assert!(wall.more);
        wall.append(parse_users(page).unwrap(), false);
        assert!(!wall.more);
        assert_eq!((wall.page, wall.users.len()), (2, 1));
    }

    #[test]
    fn github_users_preserve_order_and_exclude_bots_and_invalid_paths() {
        let users = parse_users(
            br#"[
            {"type":"User","login":"a-b","id":1,"contributions":7},
            {"type":"Bot","login":"bot","id":2,"contributions":5},
            {"type":"User","login":"../x","id":3,"contributions":3},
            {"type":"User","login":"123","id":4,"contributions":1}
        ]"#,
        )
        .unwrap();
        assert_eq!(users.len(), 2);
        assert_eq!(
            (users[0].login.as_str(), users[0].contributions),
            ("a-b", 7)
        );
        assert_eq!(users[1].id, 4);
        assert!(parse_users(b"[]").unwrap().is_empty());
        assert!(parse_users(br#"{"message":"rate limit"}"#).is_err());
    }
}
