mod categories;

pub(super) use categories::{THEME, theme_tag};

use super::{Command, Panel, Target, panel::Page, sources::Sources, ui::*};
use gpui::{prelude::*, *};
use gpui_component::{
    Disableable, ElementExt,
    button::ButtonVariants,
    checkbox::Checkbox,
    input::{InputEvent, InputState},
    live_region::LiveRegion,
    menu::{ContextMenuExt, DropdownMenu},
};
use island_core::prefs::{
    PluginHealth,
    store::{Action, Item, Sort, Source, Status},
    window::Plugin,
};
use std::{collections::BTreeSet, sync::Arc};

pub(super) const INSTALLED: usize = 0;
const DISCOVER: usize = 1;
const UPDATES: usize = 2;
const SORTS: [(Sort, &str); 4] = [
    (Sort::Recent, "最近更新"),
    (Sort::Relevance, "默认"),
    (Sort::Downloads, "下载量"),
    (Sort::Name, "名称"),
];

// 来源名称允许重复，筛选与冲突选择都必须能区分实际下载地址。
pub(super) fn source_name(source: &Source, all: &[Source]) -> SharedString {
    if all
        .iter()
        .any(|s| s.name == source.name && s.url != source.url)
    {
        format!("{} · {}", source.name, source.url).into()
    } else {
        source.name.clone().into()
    }
}

enum Layer {
    Sources,
    Store,
}

pub(super) struct Market {
    pub tab: usize,
    // 仅首装时保留用户勾选的发行票据，不能用插件 ID 跨版本或跨源续选。
    pub welcome: Option<Vec<String>>,
    pub uninstall: Option<BTreeSet<String>>,
    search: [Entity<InputState>; 3],
    pub query: String,
    queued: Option<String>,
    category: usize,
    sort: Sort,
    last_scroll: Pixels,
    bar_start: Pixels,
    pinned: bool,
    // 上次自动翻页时的（分类、卡片数）。没有进展时不重复请求。
    last_auto: Option<(usize, usize)>,
    layer: Option<(Layer, DrawerState)>,
    pub sources: Sources,
    pub shot: usize,
    pub history: bool,
}

impl Market {
    pub fn new(w: &mut Window, cx: &mut Context<Panel>) -> Self {
        let search = std::array::from_fn(|tab| {
            let hint = if tab == DISCOVER {
                "搜索插件，按 Enter 查找"
            } else {
                "搜索插件"
            };
            let state = cx.new(|cx| InputState::new(w, cx).placeholder(hint));
            cx.subscribe_in(&state, w, move |p, input, event, _, cx| {
                if p.market.tab != tab || input.read(cx).is_composing() {
                    return;
                }
                let query = input.read(cx).text().to_string();
                match event {
                    InputEvent::Change => {
                        p.scroll.set_offset(Default::default());
                        if tab == DISCOVER && query.is_empty() {
                            p.discover(query, cx);
                        }
                        cx.notify();
                    }
                    InputEvent::PressEnter { .. } if tab == DISCOVER => p.discover(query, cx),
                    _ => {}
                }
            })
            .detach();
            state
        });
        Self {
            tab: DISCOVER,
            welcome: None,
            uninstall: None,
            search,
            query: String::new(),
            // 从设置或诊断直达后，等真正返回发现列表再发起首次查询。
            queued: Some(String::new()),
            category: 0,
            sort: Sort::default(),
            last_scroll: Pixels::ZERO,
            bar_start: Pixels::ZERO,
            pinned: false,
            last_auto: None,
            layer: None,
            sources: Sources::default(),
            shot: 0,
            history: false,
        }
    }

    pub fn open(&self) -> bool {
        self.layer.is_some()
    }

    pub fn store_open(&self) -> bool {
        matches!(self.layer, Some((Layer::Store, _)))
    }

    pub fn searched(&mut self, query: &str, sort: Sort) {
        // 搜索词和排序一起确认，配置同步失败时仍沿用上一页的查询。
        self.query = query.trim().to_owned();
        self.sort = sort;
        self.last_auto = None;
    }

    // 切换来源后旧词和排队的查询都作废，回到「发现」时只加载默认列表。
    pub fn reset_search(&mut self, w: &mut Window, cx: &mut App) {
        self.search[DISCOVER].update(cx, |s, cx| s.set_value("", w, cx));
        self.query.clear();
        self.queued = Some(String::new());
        self.category = 0;
    }

    fn checked(&self, item: &Item) -> bool {
        self.welcome
            .as_ref()
            .is_some_and(|s| s.contains(&item.ticket))
    }
}

impl Panel {
    pub fn open_discover(&mut self, cx: &mut Context<Self>) {
        self.browse(DISCOVER, cx);
    }

    pub fn open_updates(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        // 启动提醒汇总全部来源，不能让旧搜索或单源筛选藏起待处理项。
        self.browse(UPDATES, cx);
        self.market.search[UPDATES].update(cx, |s, cx| s.set_value("", w, cx));
        if self.snapshot.store.filter.is_some() {
            self.send(Command::Store(Action::Filter(None)), cx);
        }
    }

    pub fn skip_welcome(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.market.welcome.take().is_some() {
            if !self.market.open() && self.detail.is_none() {
                self.focus.focus(w, cx);
            }
            cx.notify();
        }
    }

    // 保留在途票据以便失败时重试，下一批只提交仍可安装的勾选项。
    fn selected_installs(&self) -> impl Iterator<Item = &Item> {
        self.snapshot
            .store
            .items
            .iter()
            .filter(|i| self.market.checked(i) && selectable(i))
    }

    fn install_selected(&mut self, cx: &mut Context<Self>) {
        let tickets: Vec<_> = self.selected_installs().map(|i| i.ticket.clone()).collect();
        if !tickets.is_empty()
            && !self.market.search[DISCOVER].read(cx).is_composing()
            && self.snapshot.config_error.is_none()
        {
            self.send(Command::Store(Action::InstallSelected(tickets)), cx);
        }
    }

    pub(super) fn cancel_uninstall(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.market.uninstall.take().is_some() {
            self.focus.focus(w, cx);
            cx.notify();
        }
    }

    pub(super) fn can_uninstall(&self, plugin: &Plugin) -> bool {
        let store = &self.snapshot.store;
        store.managed.contains(plugin.id.as_ref())
            && !store.installing.contains_key(plugin.id.as_ref())
    }

    pub fn selection_bar(&self, pad: Pixels, cx: &Context<Self>) -> Option<Div> {
        let bar = || {
            row()
                .flex_shrink_0()
                .border_t(stroke::LINE)
                .border_color(self.colors.line)
                .px(pad)
                .py(space::LG)
        };
        if let Some(selected) = &self.market.uninstall {
            let hint = LiveRegion::new(
                "uninstall-count",
                format!("已选择 {} 个插件", selected.len()),
            );
            let cancel = button("cancel-uninstall", "取消")
                .on_click(cx.listener(|p, _, w, cx| p.cancel_uninstall(w, cx)));
            let composing = self.market.search[INSTALLED].read(cx).is_composing();
            let remove = button("uninstall-selected", "卸载所选")
                .danger()
                .disabled(selected.is_empty() || self.store_busy() || composing)
                .on_click(cx.listener(|p, _, w, cx| {
                    if let Some(ids) = &p.market.uninstall {
                        p.confirm_uninstall(ids.clone(), w, cx);
                    }
                }));
            return Some(bar().child(hint.flex_1()).child(cancel).child(remove));
        }
        self.market.welcome.as_ref()?;
        if self.page != Page::Store || self.detail.is_some() {
            return None;
        }
        let count = self.selected_installs().count();
        let installing = self.installing_selected() && (count == 0 || self.store_request.is_some());
        let label = if installing {
            "正在安装…".into()
        } else {
            format!("安装所选（{count}）")
        };
        let failed = self
            .snapshot
            .store
            .items
            .iter()
            .any(|i| i.error.is_some() && self.market.checked(i));
        let hint = if failed && !installing {
            "已保留安装失败的选项，可重试"
        } else {
            "选择想用的插件，稍后也可以安装"
        };
        Some(
            bar()
                .child(LiveRegion::new("welcome-hint", hint).flex_1().min_w_0())
                .child(
                    button("skip", "跳过")
                        .on_click(cx.listener(|p, _, w, cx| p.skip_welcome(w, cx))),
                )
                .child(
                    button("install-selected", label)
                        .primary()
                        .disabled(
                            count == 0
                                || self.store_busy()
                                || self.snapshot.config_error.is_some()
                                || self.market.search[DISCOVER].read(cx).is_composing(),
                        )
                        .on_click(cx.listener(|p, _, _, cx| p.install_selected(cx))),
                ),
        )
    }

    fn discover(&mut self, query: String, cx: &mut Context<Self>) {
        // 上一轮查询未结束时，只保留最后一次明确提交的搜索。
        let pending =
            matches!(&self.store_request, Some((_, Action::Discover(q, ..))) if q == &query);
        self.market.queued = (!pending).then_some(query);
        self.run_search(cx);
    }

    pub fn run_search(&mut self, cx: &mut Context<Self>) {
        if !self.search_busy()
            && self.page == Page::Store
            && self.detail.is_none()
            && self.market.tab == DISCOVER
            && let Some(query) = self.market.queued.take()
        {
            self.search_store(query, self.market.sort, cx);
        }
    }

    fn search_store(&mut self, query: String, sort: Sort, cx: &mut Context<Self>) {
        self.scroll.set_offset(Default::default());
        let filter = self.snapshot.store.filter.clone();
        self.send(Command::Store(Action::Discover(query, filter, sort)), cx);
    }

    fn browse(&mut self, tab: usize, cx: &mut Context<Self>) {
        if tab != INSTALLED {
            self.market.uninstall = None;
        }
        if tab != DISCOVER {
            self.market.welcome = None;
        }
        self.market.tab = tab;
        self.scroll.set_offset(Default::default());
        self.run_search(cx);
        cx.notify();
    }

    pub(super) fn show_store(&mut self, action: Action, w: &mut Window, cx: &mut Context<Self>) {
        if self.post(Command::Store(action), cx).is_some() {
            self.market.layer = Some((Layer::Store, DrawerState::open(w, cx)));
            self.market.shot = 0;
            self.market.history = false;
        }
    }

    pub fn close_drawer(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some((layer, state)) = self.market.layer.take() {
            match layer {
                Layer::Store => {
                    // 正常换批已取走目标，手动关闭时只撤销尚未发出的导入。
                    self.target
                        .take_if(|(target, _)| matches!(target, Target::Import(_)));
                    self.send(Command::Store(Action::CloseDetail), cx);
                }
                Layer::Sources => self.market.sources = Sources::default(),
            }
            state.restore(&self.focus, w, cx);
            cx.notify();
        }
    }

    pub fn set_shot(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.market.shot != index {
            self.market.shot = index;
            cx.notify();
        }
    }

    // 鼠标按下图片按钮不会转移 GPUI 的键盘焦点，方向键由整层详情接收。
    pub fn drawer_key(&mut self, key: &Keystroke, cx: &mut Context<Self>) {
        let Some((Layer::Store, state)) = &self.market.layer else {
            return;
        };
        if key.modifiers.modified() || key.is_ime_in_progress() {
            return;
        }
        let catalog = &self.snapshot.store;
        if let Some(item) = &catalog.detail
            && item.screenshots.len() > 1
        {
            let count = item.screenshots.len();
            let delta = match key.key.as_str() {
                "left" => count - 1,
                "right" => 1,
                _ => return,
            };
            self.set_shot((self.market.shot + delta) % count, cx);
        } else if !catalog.imports.is_empty() {
            // 只读行没有 Tab 停靠点；抽屉的滚动条不绑定键盘，沿用它的滚动句柄。
            let scroll = &state.scroll;
            let by = |dy| scroll.set_offset(scroll.offset() + point(Pixels::ZERO, dy));
            match key.key.as_str() {
                "up" => by(typography::BODY_LINE),
                "down" => by(-typography::BODY_LINE),
                "pageup" => by(scroll.bounds().size.height),
                "pagedown" => by(-scroll.bounds().size.height),
                "home" => scroll.set_offset(Default::default()),
                "end" => scroll.scroll_to_bottom(),
                _ => return,
            }
            cx.notify();
        } else {
            return;
        }
        cx.stop_propagation();
    }

    pub fn install_error_bar(&self, cx: &Context<Self>) -> Option<Div> {
        let (ticket, reason) = self.install_errors.front()?;
        let catalog = &self.snapshot.store;
        // 匹配的详情已有就地错误。在源管理等其他浮层中仍须让失败提示可见、可关闭。
        if self.market.store_open()
            && catalog
                .detail
                .as_ref()
                .is_some_and(|item| item.ticket == *ticket && item.error.is_some())
        {
            return None;
        }
        Some(
            info_bar(self.colors, Severity::Error, reason.clone()).child(
                icon_button("dismiss-install", "\u{e711}", "关闭安装提示").on_click(cx.listener(
                    |p, _, _, cx| {
                        p.install_errors.pop_front();
                        cx.notify();
                    },
                )),
            ),
        )
    }

    pub fn drawer(
        &self,
        w: &Window,
        notification: &mut Option<Div>,
        cx: &mut Context<Self>,
    ) -> Option<gpui_base::Sheet> {
        let (layer, state) = self.market.layer.as_ref()?;
        let c = self.colors;
        let catalog = &self.snapshot.store;
        let loading = matches!(
            self.store_request,
            Some((_, Action::Detail(_) | Action::Import(_)))
        );
        let mut drawer = match (layer, loading, &catalog.detail) {
            (Layer::Sources, ..) => self.source_drawer(cx),
            (_, false, Some(item)) => self.store_drawer(item, cx),
            (_, false, None) if !catalog.imports.is_empty() => self.import_drawer(w, cx),
            _ => {
                let status = if loading {
                    caption(c, "正在读取插件信息…")
                } else {
                    let error = catalog
                        .error
                        .as_deref()
                        .or(self.error.as_deref())
                        .unwrap_or("插件详情已不可用");
                    info_bar(c, Severity::Error, error.to_owned())
                };
                Drawer {
                    title: "插件详情",
                    body: column().child(status),
                    footer: None,
                }
            }
        };
        // 完成和撤销按钮必须位于当前焦点层内。
        let error = self.install_error_bar(cx);
        if error.is_some() || notification.is_some() {
            drawer.footer = Some(
                column()
                    .children(error)
                    .children(notification.take())
                    .children(drawer.footer),
            );
        }
        let weak = cx.weak_entity();
        let width = match layer {
            Layer::Sources => drawer::SOURCES,
            Layer::Store => (w.viewport_size().width * drawer::STORE_RATIO)
                .clamp(drawer::STORE_MIN, drawer::STORE_MAX),
        };
        Some(drawer.render(
            c,
            state,
            width,
            move |_, w, cx| {
                // Sheet 的 Cancel 默认继续冒泡，同一次 Esc 不能再跳过首装。
                cx.stop_propagation();
                let _ = weak.update(cx, |p, cx| p.close_drawer(w, cx));
            },
            cx,
        ))
    }

    pub fn plugins(&mut self, width: Pixels, cx: &Context<Self>) -> Div {
        let c = self.colors;
        let tab = self.market.tab;
        let snapshot = self.snapshot.clone();
        let catalog = &snapshot.store;
        let busy = self.store_busy();
        let refreshing = if tab == DISCOVER {
            self.search_busy()
        } else {
            busy
        };
        let locked = busy || snapshot.config_error.is_some();
        let input = self.market.search[tab].read(cx);
        let composing = tab == DISCOVER && input.is_composing();
        let query = input.text().to_string();
        let failed = catalog.error.is_some() || !catalog.search_errors.is_empty();
        let (label, refresh) = if tab == DISCOVER {
            let label = if failed { "重试" } else { "刷新" };
            let search = Action::Discover(query.clone(), catalog.filter.clone(), self.market.sort);
            (label, Command::Store(search))
        } else {
            let check = if tab == INSTALLED {
                Action::RefreshAll
            } else {
                Action::Refresh
            };
            ("检查更新", Command::Store(check))
        };
        let mut header = row()
            .flex_wrap()
            .child(
                title(if tab == DISCOVER {
                    "插件商店"
                } else {
                    "已安装插件"
                })
                .flex_1()
                .min_w(px(134.)),
            )
            .when(tab == DISCOVER, |r| {
                r.child("显示截图").child(toggle(
                    "show-screenshots",
                    "显示截图",
                    catalog.show_screenshots,
                    self.store_toggle_locked(),
                    cx.listener(|p, &on, _, cx| {
                        p.send(Command::Store(Action::ShowScreenshots(on)), cx)
                    }),
                ))
            })
            .when(tab == UPDATES, |r| {
                r.child("启动时自动更新").child(toggle(
                    "auto-update-plugins",
                    "启动时自动更新插件",
                    catalog.auto_update,
                    self.store_toggle_locked(),
                    cx.listener(|p, &on, _, cx| p.send(Command::Store(Action::AutoUpdate(on)), cx)),
                ))
            })
            .child(
                button("sources", "插件源").on_click(cx.listener(|p, _, w, cx| {
                    p.market.layer = Some((Layer::Sources, DrawerState::open(w, cx)));
                    cx.notify();
                })),
            )
            .when(tab == INSTALLED, |r| {
                r.child(
                    button("import", "导入插件包")
                        .disabled(busy || self.picking)
                        .on_click(cx.listener(|p, _, w, cx| p.pick(Pick::Package, w, cx))),
                )
            })
            .child(
                self.action(
                    "refresh-store",
                    if refreshing { "处理中…" } else { label },
                    refresh,
                    cx,
                )
                .disabled(refreshing || composing),
            );
        let mut filters = row().justify_between();
        if tab != DISCOVER {
            let weak = cx.weak_entity();
            let tabs = selector(
                key("plugin-tabs"),
                vec![
                    format!("全部 {}", snapshot.plugins.len()).into(),
                    format!("可更新 {}", catalog.updates.len()).into(),
                ],
                usize::from(tab == UPDATES),
                move |index, _, cx| {
                    let _ = weak.update(cx, |p, cx| p.browse([INSTALLED, UPDATES][index], cx));
                },
            );
            filters = filters.child(div().w(layout::MARKET_TABS).flex_shrink_0().child(tabs));
        }
        let compact = width < layout::TOOLBAR_WRAP_AT;
        if tab != INSTALLED {
            let search = search_box(&self.market.search[tab], "搜索插件");
            let list: Vec<_> = catalog.sources.iter().filter(|s| s.enabled).collect();
            let index = list
                .iter()
                .position(|s| catalog.filter.as_ref() == Some(&s.url))
                .map_or(0, |i| i + 1);
            let urls: Vec<_> = list.iter().map(|s| s.url.clone()).collect();
            let weak = cx.weak_entity();
            let source = combo(
                key("filter-store"),
                "筛选插件源",
                std::iter::once("全部来源".into())
                    .chain(list.into_iter().map(|s| source_name(s, &catalog.sources)))
                    .collect(),
                index,
                busy,
                move |i, _, cx| {
                    let _ = weak.update(cx, |p, cx| {
                        p.scroll.set_offset(Default::default());
                        let url = i.checked_sub(1).map(|i| urls[i].clone());
                        p.send(Command::Store(Action::Filter(url)), cx);
                    });
                },
            );
            if tab == DISCOVER {
                let selected = match self.store_request {
                    Some((_, Action::Discover(_, _, sort))) => sort,
                    _ => self.market.sort,
                };
                let sort = combo(
                    key("store-sort"),
                    "插件排序",
                    SORTS.iter().map(|&(_, label)| label.into()).collect(),
                    SORTS
                        .iter()
                        .position(|&(s, _)| s == selected)
                        .expect("商店排序选项"),
                    refreshing || composing,
                    cx.processor(|p, index: usize, _, cx| {
                        // 排序只重查已提交的词，不能把尚未按回车的草稿发给源。
                        p.search_store(p.market.query.clone(), SORTS[index].0, cx);
                    }),
                )
                .w(layout::PLUGIN_TAB);
                filters = filters.child(row().child(source).child(sort)).child(search);
            } else if compact {
                filters = filters
                    .flex_wrap()
                    .child(row().w_full().justify_between().child(source).child(search));
            } else {
                filters = filters.child(row().child(source).child(search));
            }
        }
        let submitted = tab == DISCOVER && self.market.query == query.trim();
        let query = query.trim().to_lowercase();
        let contains = |text: &str| text.to_lowercase().contains(&query);
        let matches = |id: &str, name: &str, author: Option<&str>, description: Option<&str>| {
            query.is_empty()
                || [
                    id,
                    name,
                    author.unwrap_or_default(),
                    description.unwrap_or_default(),
                ]
                .into_iter()
                .any(contains)
        };
        let mut cards = grid(width, tile::PLUGIN_MIN);
        let mut shown = 0;
        let mut tickets = Vec::new();
        if tab == INSTALLED {
            let mut eligible = BTreeSet::new();
            for p in snapshot.plugins.iter().filter(|p| {
                matches(
                    &p.id,
                    &p.name,
                    p.author.as_deref(),
                    p.description.as_deref(),
                )
            }) {
                let available = self.market.uninstall.is_some() && self.can_uninstall(p);
                if available {
                    eligible.insert(p.id.to_string());
                }
                cards = cards.child(self.installed_card(p, available, cx));
                shown += 1;
            }
            let action = if let Some(selected) = &mut self.market.uninstall {
                // 输入法组词期间不因临时拼音丢掉勾选。
                if !input.is_composing() {
                    selected.retain(|id| eligible.contains(id));
                }
                let all = !eligible.is_empty() && *selected == eligible;
                let label = if query.is_empty() {
                    "全选"
                } else {
                    "全选匹配项"
                };
                focus_target(Checkbox::new("select-all-uninstall"))
                    .label(label)
                    .checked(all)
                    .indeterminate(!selected.is_empty() && !all)
                    .disabled(eligible.is_empty() || input.is_composing())
                    .on_change(cx.listener(move |p, &checked, _, cx| {
                        let ids = if checked {
                            eligible.clone()
                        } else {
                            BTreeSet::new()
                        };
                        p.market.uninstall = Some(ids);
                        cx.notify();
                    }))
                    .into_any_element()
            } else {
                button("batch-uninstall", "批量卸载")
                    .disabled(busy || catalog.managed.is_empty())
                    .on_click(cx.listener(|p, _, w, cx| {
                        p.market.uninstall = Some(BTreeSet::new());
                        p.focus.focus(w, cx);
                        cx.notify();
                    }))
                    .into_any_element()
            };
            let search = search_box(&self.market.search[tab], "搜索插件");
            filters = filters.child(row().gap(space::MD).child(action).child(search));
        } else {
            let items = if tab == UPDATES {
                &catalog.updates
            } else {
                &catalog.items
            };
            for item in items {
                if !submitted
                    && !matches(
                        &item.id,
                        &item.name,
                        item.author.as_deref(),
                        item.description.as_deref(),
                    )
                    // 发现搜索也命中标签，按 Enter 前的本地预筛不能提前丢掉这些勾选。
                    && (tab != DISCOVER || !item.tags.iter().any(|tag| contains(tag)))
                {
                    continue;
                }
                // 分类只切换视图，首装时允许跨分类勾选，搜索和换版仍需裁剪失效票据。
                if tab == UPDATES && item.status == Status::Update
                    || tab == DISCOVER
                        && self.market.checked(item)
                        && (selectable(item) || item.status == Status::Busy)
                {
                    tickets.push(item.ticket.clone());
                }
                if tab == DISCOVER && !categories::matches(item, self.market.category) {
                    continue;
                }
                cards = cards.child(self.store_card(item, cx));
                shown += 1;
            }
        }
        if tab == UPDATES {
            let label = if query.is_empty() && catalog.filter.is_none() {
                "全部更新"
            } else {
                "更新匹配项"
            };
            let disabled = locked || tickets.is_empty();
            header = header.child(
                self.action(
                    "update-all",
                    label,
                    Command::Store(Action::UpdateAll(tickets)),
                    cx,
                )
                .primary()
                .disabled(disabled),
            );
        } else if !busy
            && !composing
            && let Some(selected) = &mut self.market.welcome
        {
            // 等输入法选词后再裁剪，避免临时拼音清空选择。
            *selected = tickets;
        }
        let searching = self.market.queued.is_some()
            || matches!(self.store_request, Some((_, Action::Discover(..))));
        // 未提交的输入只筛选本地结果，不能触发旧查询的分页。
        let more = submitted && catalog.more && !searching && !input.is_composing();
        if tab == DISCOVER {
            // totalHits 是单源原始命中数；有本地筛选时只数卡片。
            let summary = match catalog.total_hits {
                _ if searching => "正在搜索…".into(),
                Some(total) if more && self.market.category == 0 => {
                    format!("已显示 {shown} / {total}")
                }
                _ if !submitted || failed || catalog.more => format!("已显示 {shown} 个"),
                _ => format!("共 {shown} 个"),
            };
            let tags = row()
                .items_start()
                .child(self.category_tags(compact, cx))
                .child(
                    caption(c, summary)
                        .line_height(control::HEIGHT)
                        .flex_shrink_0(),
                );
            filters = column().gap(space::MD).child(filters).child(tags);
        }
        let bar = column().gap(space::SECTION).child(header).child(filters);
        let mut body = column().gap(space::SECTION);
        if !self.market.open()
            && let Some(e) = &catalog.error
        {
            body = body.child(info_bar(c, Severity::Error, e.clone()));
        }
        for source in catalog
            .sources
            .iter()
            .filter(|s| tab == INSTALLED || catalog.filter.as_ref().is_none_or(|u| u == &s.url))
        {
            if tab != DISCOVER
                && let Some(e) = catalog.source_errors.get(&source.url)
            {
                body = body.child(div().id(key(&source.url)).child(info_bar(
                    c,
                    Severity::Warning,
                    format!("{}：{e}", source.name),
                )));
            }
        }
        let errors = if tab == DISCOVER {
            &catalog.search_errors
        } else {
            &catalog.check_errors
        };
        for (i, e) in errors.iter().enumerate() {
            body = body.child(div().id(("check-error", i)).child(info_bar(
                c,
                Severity::Warning,
                e.clone(),
            )));
        }
        if shown == 0 {
            let message = match tab {
                _ if refreshing => "正在检查插件…",
                DISCOVER if catalog.more || failed => "已加载的插件中没有匹配项",
                _ if !query.is_empty() => "没有匹配的插件",
                INSTALLED => "还没有安装插件",
                _ if !catalog.sources.iter().any(|s| s.enabled) => "请先在插件源中添加或启用来源",
                DISCOVER if self.market.category != 0 => "该分类暂无插件",
                UPDATES => "暂无可用更新",
                _ => "暂无可用插件",
            };
            let placeholder =
                empty(c, "\u{eca5}", message).when(tab == INSTALLED && query.is_empty(), |d| {
                    d.child(
                        button("discover", "打开插件商店")
                            .primary()
                            .on_click(cx.listener(|p, _, w, cx| p.navigate(Page::Store, w, cx))),
                    )
                });
            body = body.child(placeholder);
        } else {
            body = body.child(cards);
        }
        if more {
            body = body.child(self.discover_footer(shown, cx));
        }
        let page = column().gap(space::SECTION);
        if tab != DISCOVER {
            return page.child(bar).child(body);
        }
        // 跟随实际滚动方向（含拖动滚动条），停下时保持状态，不靠定时器或复制控件。
        let y = self.scroll.offset().y;
        if y != self.market.last_scroll {
            self.market.pinned = y > self.market.last_scroll && y < Pixels::ZERO;
        }
        let lift = if self.market.pinned {
            -y - self.market.bar_start + space::INSET
        } else {
            Pixels::ZERO
        };
        let bar = div()
            .on_prepaint(cx.processor(|p, bounds: Bounds<Pixels>, _, _| {
                // 预绘制时 GPUI 已裁掉越界滚动量；原位需包含顶栏前方高度可变的页面提示。
                p.market.last_scroll = p.scroll.offset().y;
                p.market.bar_start = bounds.top() - p.scroll.bounds().top() - p.market.last_scroll;
            }))
            .child(bar.when(lift > Pixels::ZERO, |b| {
                b.relative()
                    .top(lift)
                    .my(-space::INSET)
                    .pt(space::INSET)
                    .pb(space::INSET - stroke::LINE)
                    .border_b(stroke::LINE)
                    .border_color(c.line)
                    .bg(c.bg)
            }));
        // 只裁掉顶栏覆盖的区域，不移动卡片或改变 Tab 顺序、滚动范围和图片可见性判断。
        let clip = (lift + space::INSET - space::SECTION).max(Pixels::ZERO);
        let results = div()
            .mt(clip)
            .overflow_hidden()
            .child(body.mt(-clip))
            .on_action(cx.listener(|p, _: &Reveal, _, cx| {
                // 键盘定位卡片时让出顶栏，避免焦点落在覆盖区。
                p.market.pinned = false;
                p.market.last_scroll = Pixels::ZERO;
                cx.notify();
                cx.propagate();
            }));
        page.child(bar).child(results)
    }

    fn discover_footer(&self, shown: usize, cx: &Context<Self>) -> Div {
        let footer = row().justify_center().min_h(control::HEIGHT);
        if matches!(self.store_request, Some((_, Action::More))) {
            return footer.child(
                LiveRegion::new("more", "正在加载更多插件…").text_color(self.colors.secondary),
            );
        }
        let page = (self.market.category, shown);
        if self.market.last_auto == Some(page) {
            return footer.child(
                self.action("more", "加载更多", Command::Store(Action::More), cx)
                    .disabled(self.search_busy()),
            );
        }
        if self.search_busy() || self.market.open() {
            return footer;
        }
        let height = tile::store_height(self.snapshot.store.show_screenshots);
        footer.on_prepaint(cx.processor(move |p, bounds: Bounds<Pixels>, w, cx| {
            // 剩一行时预取。预绘制期间的 notify 会被丢弃，下一帧再显示加载状态。
            if w.is_visible() && bounds.top() <= w.content_mask().bounds.bottom() + height {
                p.market.last_auto = Some(page);
                p.send(Command::Store(Action::More), cx);
                cx.on_next_frame(w, |_, _, cx| cx.notify());
            }
        }))
    }

    fn installed_card(&self, p: &Plugin, available: bool, cx: &Context<Self>) -> AnyElement {
        let c = self.colors;
        let id = p.id.clone();
        let selected = self.market.uninstall.as_ref();
        let checked = available && selected.is_some_and(|s| s.contains(id.as_ref()));
        let choose = {
            let id = id.clone();
            move |p: &mut Panel, cx: &mut Context<Panel>| {
                if let Some(selected) = &mut p.market.uninstall {
                    if !selected.remove(id.as_ref()) {
                        selected.insert(id.to_string());
                    }
                    cx.notify();
                }
            }
        };
        let link = if selected.is_some() {
            let choose = choose.clone();
            tile_link(c, "select-plugin", format!("选择 {}", p.name))
                .disabled(!available)
                .tab_stop(false)
                .on_click(cx.listener(move |p, _, _, cx| choose(p, cx)))
        } else {
            self.plugin_link(&id, format!("打开 {} 的设置", p.name), cx)
        };
        let link = link
            .child(identity(
                tile_icon(
                    c,
                    &id,
                    p.icon.as_ref(),
                    p.image.as_deref().and_then(|i| self.images.get(i)),
                    tile::ICON,
                ),
                heading(p.name.clone()).truncate(),
                p.author.as_ref().map(|s| caption(c, s.clone())),
                version(c, None, &p.version),
            ))
            .when_some(p.description.clone(), |d, text| {
                d.child(description(c, text))
            });
        let (status, ink) = match p.health {
            PluginHealth::Disabled => ("已停用", c.secondary),
            PluginHealth::Running => ("运行中", c.positive),
            PluginHealth::Warning { .. } => ("运行有警告", c.warning),
            PluginHealth::SafeMode { .. } => ("已隔离", c.warning),
            _ => ("加载失败", c.danger),
        };
        let card = group(c)
            .min_h(tile::INSTALLED_HEIGHT)
            .when(checked, |d| {
                d.border_color(c.accent).bg(c.section.blend(tint(c.accent)))
            })
            .child(link)
            .id(key(("installed", &id)));
        let footer = footer().child(caption(c, status).text_color(ink));
        if selected.is_some() {
            let choice = focus_target(Checkbox::new("select-uninstall"))
                .label(if available {
                    "选择"
                } else if self.snapshot.store.installing.contains_key(id.as_ref()) {
                    "正在安装"
                } else {
                    "开发插件"
                })
                .accessibility_label(format!("选择卸载 {}", p.name))
                .checked(checked)
                .disabled(!available)
                .on_change(cx.listener(move |p, _, _, cx| choose(p, cx)));
            return card.child(footer.child(choice)).into_any_element();
        }
        let menu = Self::plugin_menu(id.clone(), cx);
        let more = icon_button("plugin-menu", "\u{e712}", format!("{} 的更多操作", p.name))
            .dropdown_menu(menu.clone());
        let toggle = toggle(
            "enable",
            format!("启用 {}", p.name),
            p.policy.enabled,
            self.snapshot.config_error.is_some(),
            cx.listener(move |p, checked, _, cx| p.send(Command::Enable(id.clone(), *checked), cx)),
        );
        card.child(footer.child(row().child(more).child(toggle)))
            .context_menu(menu)
            .occlude(true)
            .into_any_element()
    }

    fn store_card(&self, item: &Item, cx: &Context<Self>) -> Stateful<Div> {
        let c = self.colors;
        let show_screenshots = self.market.tab == DISCOVER && self.snapshot.store.show_screenshots;
        let theme = categories::has_tag(item, THEME);
        let id = item.id.clone();
        let size = byte_size(item.size);
        let updated = plugin_updated(item.published.as_deref());
        let mut label = format!("查看 {} 的详情，插件大小 {size}", item.name);
        if let Some(name) = &item.author {
            label.push_str("，作者 ");
            label.push_str(name);
        }
        if theme {
            label.push('，');
            label.push_str(THEME);
        }
        if let Some(text) = &updated {
            label.push('，');
            label.push_str(text);
        }
        // 错误占用摘要的两行，完整原因仍可在详情查看，不把操作挤出卡片。
        let showing = self.install_errors.front().map(|(ticket, _)| ticket);
        let error = item
            .error
            .as_ref()
            .filter(|_| showing != Some(&item.ticket));
        let link = tile_link(c, "details", label)
            .disabled(self.store_busy())
            .flex_1()
            .overflow_hidden()
            .py(space::INSET)
            .child(
                identity(
                    self.store_images.icon(c, item, tile::ICON),
                    row()
                        .child(heading(item.name.clone()).truncate())
                        .when(theme, |r| r.child(theme_tag(c))),
                    item.author.as_deref().map(|name| author(c, name)),
                    version(c, item.installed.as_deref(), &item.version)
                        .child(div().flex_shrink_0().child(format!("· {size}"))),
                )
                .h(tile::STORE_IDENTITY),
            )
            .when(show_screenshots, |d| {
                d.child(
                    self.store_images
                        .screenshot(c, item.screenshots.first())
                        .h(tile::STORE_SCREENSHOT),
                )
            })
            .when_some(error.or(item.description.as_ref()), |d, text| {
                d.child(
                    description(c, text.clone()).when(error.is_some(), |s| s.text_color(c.danger)),
                )
            })
            .on_click(
                cx.listener(move |p, _, w, cx| p.show_store(Action::Detail(id.clone()), w, cx)),
            );
        let count = row()
            .gap(space::XS)
            .text_color(c.secondary)
            .when_some(item.downloads, |r, n| {
                r.child(icon("\u{e896}").text_size(typography::ICON_SMALL))
                    .child(caption(c, n.to_string()))
            })
            .child(caption(c, item.source.clone()).truncate());
        group(c)
            .h(tile::store_height(show_screenshots))
            .when(self.market.checked(item), |d| d.border_color(c.accent))
            .child(link)
            .child(
                footer()
                    .flex_shrink_0()
                    .child(
                        column()
                            .flex_1()
                            .h(typography::CAPTION_LINE * 2.)
                            .justify_center()
                            .gap_0()
                            .child(count)
                            .when_some(updated, |d, text| d.child(caption(c, text).truncate())),
                    )
                    .child(self.store_action(item, cx)),
            )
            .id(key(("store", &item.id)))
    }

    pub fn store_action(&self, item: &Item, cx: &Context<Self>) -> AnyElement {
        let busy = self.store_busy();
        if let Some(selected) = &self.market.welcome
            && item.status == Status::Install
            && item.selected_url.is_none()
        {
            let ticket = item.ticket.clone();
            return focus_target(Checkbox::new("select-install"))
                .label("选择")
                .accessibility_label(format!("选择 {}", item.name))
                .checked(selected.contains(&ticket))
                .disabled(busy || !selectable(item) || self.snapshot.config_error.is_some())
                .on_change(cx.listener(move |p, &checked, _, cx| {
                    if !p.store_busy()
                        && let Some(selected) = &mut p.market.welcome
                    {
                        selected.retain(|t| *t != ticket);
                        if checked {
                            selected.push(ticket.clone());
                        }
                        cx.notify();
                    }
                }))
                .into_any_element();
        }
        let install = |label| {
            self.action(
                "install",
                label,
                Command::Store(Action::Install(item.ticket.clone())),
                cx,
            )
            .primary()
            .disabled(busy || item.ticket.is_empty() || self.snapshot.config_error.is_some())
        };
        match item.status {
            Status::Install => install("安装"),
            Status::Update => install("更新"),
            Status::Conflict => {
                let id = item.id.clone();
                button("choose-source", "选择来源")
                    .disabled(busy || self.market.open())
                    .on_click(cx.listener(move |p, _, w, cx| {
                        p.show_store(Action::Detail(id.clone()), w, cx)
                    }))
            }
            Status::Busy => button("installing", "处理中…").disabled(true),
            Status::Incompatible => button("incompatible", "不兼容").disabled(true),
            Status::Installed if self.market.tab == DISCOVER => {
                let id: Arc<str> = item.id.as_str().into();
                let trigger = self
                    .plugin_focus
                    .as_ref()
                    .filter(|(plugin, _)| !self.market.open() && **plugin == item.id);
                button("open-settings", "打开")
                    .accessibility_label(format!("打开 {} 的设置", item.name))
                    // 商店可能先报告已安装，运行时清单到达后即可打开，停用也可编辑。
                    .disabled(!self.snapshot.plugins.iter().any(|p| *p.id == item.id))
                    .when_some(trigger, |b, (_, f)| b.track_focus(f))
                    .on_click(cx.listener(move |p, _, w, cx| {
                        cx.stop_propagation();
                        p.go_settings(id.clone(), None, w, cx);
                    }))
            }
            Status::Installed => button("installed", "已安装").disabled(true),
        }
        .into_any_element()
    }
}

fn selectable(item: &Item) -> bool {
    item.status == Status::Install
        && item.installed.is_none()
        && item.selected_url.is_none()
        && !item.ticket.is_empty()
}

fn identity(icon: Div, title: Div, author: Option<Div>, version: Div) -> Div {
    row().w_full().gap(space::MD).child(icon).child(
        column()
            .flex_1()
            .gap_0()
            .child(title)
            .children(author.map(|s| s.truncate()))
            .child(version.map(typography::caption).truncate()),
    )
}

fn description(c: Colors, text: String) -> Div {
    div()
        .w_full()
        .whitespace_normal()
        .line_clamp(typography::SUMMARY_LINES)
        .text_ellipsis()
        .text_color(c.secondary)
        .child(text)
}

fn footer() -> Div {
    // 与卡片可点击区的内边距一致，底部留出一行完整操作高度。
    let bottom = tile::link_inset();
    row()
        .w_full()
        .px(space::CARD_X)
        .pb(bottom)
        .min_h(control::HEIGHT + bottom)
        .justify_between()
}
