use super::{
    Command, Panel,
    market::{THEME, theme_tag},
    store_image::StoreImages,
    ui::{self, *},
};
use gpui::{Div, Role, SharedString, Stateful, Window, div, prelude::*};
use gpui_component::{Disableable, button::ButtonVariants, live_region::LiveRegion};
use island_core::prefs::store::{Action, Item, Status};

fn present(value: &str) -> Option<&str> {
    (!value.trim().is_empty()).then_some(value)
}

fn import_list(
    c: Colors,
    images: &StoreImages,
    items: &[Item],
    installing: bool,
    w: &Window,
) -> (Stateful<Div>, Vec<String>, String) {
    let mut files = group(c)
        .id("imports")
        .role(Role::List)
        .aria_label("本地插件包");
    let mut tickets = Vec::new();
    let mut errors = 0;
    for (index, item) in items.iter().enumerate() {
        // 失败后仍有票据的可用项允许重试；不能按 ID 从在线列表补票。
        let ready =
            matches!(item.status, Status::Install | Status::Update) && !item.ticket.is_empty();
        if ready {
            tickets.push(item.ticket.clone());
        }
        let pending = ready && installing;
        let error = item.error.as_deref().filter(|_| !pending);
        errors += usize::from(error.is_some());
        let (status, ink) = match item.status {
            _ if pending || item.status == Status::Busy => ("正在安装…", c.secondary),
            _ if ready && error.is_some() => ("安装失败", c.danger),
            Status::Install if ready => ("待安装", c.accent),
            Status::Update if ready => ("待更新", c.accent),
            Status::Installed => ("已安装", c.positive),
            Status::Conflict => ("有冲突", c.danger),
            _ => ("无法安装", c.danger),
        };
        let id = present(&item.id);
        let source = (item.name != item.source).then_some(item.source.as_str());
        let author_name = item.author.as_deref().and_then(present);
        let old = item
            .installed
            .as_deref()
            .filter(|_| item.status == Status::Update);
        let title = row()
            .items_start()
            .child(heading(item.name.clone()).flex_1())
            .child(div().flex_shrink_0().text_color(ink).child(status));
        let metadata = id.map(|id| {
            row()
                .flex_wrap()
                .children(author_name.map(|name| author(c, name)))
                .child(caption(c, id.to_owned()))
                .child(version(c, old, &item.version).map(typography::caption))
        });
        let info = column()
            .flex_1()
            .gap(space::XXS)
            .child(title)
            .children(metadata)
            .children(source.map(|name| caption(c, name.to_owned())))
            .children(error.map(|reason| div().text_color(c.danger).child(reason.to_owned())));
        let file = row()
            .items_start()
            .px(space::CARD_X)
            .py(space::CARD_Y)
            .gap(space::MD)
            .child(images.icon(c, item, tile::ICON_COMPACT))
            .child(info)
            .id(("import", index))
            .role(Role::ListItem)
            .when(w.is_a11y_active(), |r| {
                let mut label = item.name.clone();
                let new = present(&item.version);
                let fields = [id, old, new, author_name, source, Some(status), error];
                for text in fields.into_iter().flatten() {
                    label.push('，');
                    label.push_str(text);
                }
                r.aria_label(label)
            });
        files = files
            .when(index > 0, |d| d.child(setting_divider(c)))
            .child(file);
    }
    let total = items.len();
    let summary = if installing {
        format!("正在安装 {} 个插件…", tickets.len())
    } else if errors != 0 {
        format!("共 {total} 个插件包，{errors} 个出错")
    } else {
        format!("共 {total} 个插件包")
    };
    (files, tickets, summary)
}

impl Panel {
    pub(super) fn import_drawer(&self, w: &Window, cx: &Context<Self>) -> ui::Drawer {
        let c = self.colors;
        let catalog = &self.snapshot.store;
        let installing = matches!(self.store_request, Some((_, Action::InstallLocal(_))));
        let (files, tickets, summary) =
            import_list(c, &self.store_images, &catalog.imports, installing, w);
        let summary = LiveRegion::new("import-summary", summary)
            .min_w_0()
            .flex_1();
        let count = tickets.len();
        let close = if installing || count == 0 {
            "关闭"
        } else {
            "取消"
        };
        let close = button("cancel-import", close)
            .on_click(cx.listener(|p, _, w, cx| p.close_drawer(w, cx)));
        let config_error = self.snapshot.config_error.as_ref();
        let label = format!("安装全部可用项（{count}）");
        let command = Command::Store(Action::InstallLocal(tickets));
        let install = self
            .action("install-local", label, command, cx)
            .primary()
            .disabled(count == 0 || self.store_busy() || config_error.is_some());
        let error = config_error.or(catalog.error.as_ref());
        ui::Drawer {
            title: "导入插件包",
            body: column()
                .children(error.map(|reason| info_bar(c, Severity::Error, reason.clone())))
                .child(files),
            footer: Some(row().child(summary).child(close).child(install)),
        }
    }

    pub(super) fn store_drawer(&self, item: &Item, cx: &Context<Self>) -> ui::Drawer {
        let c = self.colors;
        let mut body = column()
            .w_full()
            .flex_shrink_0()
            .child(self.store_summary(item))
            .children(self.store_gallery(item, cx))
            .children(self.store_notes(item, cx))
            .when_some(item.readme.as_deref().and_then(present), |el, text| {
                el.child(ui::section("介绍", introduction(c, text)))
            });
        let fields = [
            ("插件 ID", present(&item.id)),
            ("开源协议", item.license.as_deref().and_then(present)),
            ("仓库地址", item.repository.as_deref().and_then(present)),
        ];
        if fields.iter().any(|(_, value)| value.is_some()) {
            let rows = fields.into_iter().filter_map(|(label, value)| {
                let text = div().flex_1().min_w_0().child(value?.to_owned());
                let name = div()
                    .w(drawer::META_LABEL)
                    .flex_shrink_0()
                    .text_color(c.secondary);
                Some(row().items_start().child(name.child(label)).child(text))
            });
            body = body.child(ui::divider(c)).child(column().children(rows));
        }

        // 同名源也可能提供不同的包；只有快照确认的 URL 可以解除选源限制。
        let choosing = item.status == Status::Conflict || item.selected_url.is_some();
        let selected = item
            .sources
            .iter()
            .position(|s| Some(&s.url) == item.selected_url.as_ref());
        let unresolved = choosing && selected.is_none();
        if choosing && !item.sources.is_empty() {
            body = body.child(self.store_source_picker(item, selected, cx));
        }
        let source = if unresolved {
            Some("请选择来源")
        } else {
            present(&item.source)
        };
        let local = item.sources.is_empty() && !item.source.is_empty();
        let from = column().flex_1().gap_0().when_some(source, |el, name| {
            el.child(caption(
                c,
                if local {
                    "本地文件"
                } else {
                    "下载来源"
                },
            ))
            .child(div().truncate().child(name.to_owned()))
        });
        let install = if unresolved {
            let label = if item.installed.is_some() {
                "更新"
            } else {
                "安装"
            };
            ui::button("choose-source", label)
                .disabled(true)
                .into_any_element()
        } else {
            self.store_action(item, cx)
        };
        let footer = column()
            .when_some(
                item.error
                    .as_deref()
                    .or(self.snapshot.store.error.as_deref())
                    .and_then(present),
                |el, error| el.child(ui::info_bar(c, ui::Severity::Error, error.to_owned())),
            )
            .child(row().child(from).child(install));
        ui::Drawer {
            title: if local {
                "导入插件包"
            } else {
                "插件详情"
            },
            body,
            footer: Some(footer),
        }
    }

    fn store_notes(&self, item: &Item, cx: &Context<Self>) -> Option<Div> {
        let c = self.colors;
        let current = item.release_notes.as_deref();
        if !item.more_history && item.history.is_empty() {
            return current.map(|text| section("本次更新", introduction(c, text)));
        }
        let tabs = selector(
            key(("release-notes", &item.ticket)),
            vec!["本次更新".into(), "历史更新".into()],
            usize::from(self.market.history),
            cx.processor(|p, index: usize, _, cx| {
                p.market.history = index == 1;
                if p.market.history
                    && let Some(item) = &p.snapshot.store.detail
                    && item.history.is_empty()
                {
                    p.send(Command::Store(Action::History(item.ticket.clone())), cx);
                }
                cx.notify();
            }),
        );
        let mut notes = column().flex_shrink_0().gap(space::MD).child(
            row()
                .justify_between()
                .child(heading("更新日志"))
                .child(div().w(control::COMBO).child(tabs)),
        );
        let missing = || caption(c, "此版本未提供更新说明");
        if !self.market.history {
            return Some(notes.child(current.map_or_else(missing, |text| introduction(c, text))));
        }
        for entry in &item.history {
            let version = div()
                .font_weight(typography::EMPHASIS)
                .child(entry.version.clone());
            let title = row()
                .justify_between()
                .child(version)
                .when_some(plugin_updated(entry.published.as_deref()), |r, date| {
                    r.child(caption(c, date))
                });
            let body = match &entry.notes {
                Ok(Some(text)) => introduction(c, text),
                Ok(None) => missing(),
                Err(()) => caption(c, "无法读取或验证此版本的更新说明").text_color(c.danger),
            };
            notes = notes.child(column().gap(space::XS).child(title).child(body));
        }
        if matches!(self.store_request, Some((_, Action::History(_)))) {
            notes = notes.child(
                LiveRegion::new("loading-history", "正在读取历史更新…").text_color(c.secondary),
            );
        } else if item.more_history {
            let load = Command::Store(Action::History(item.ticket.clone()));
            let label = if item.history.is_empty() {
                "加载历史更新"
            } else {
                "加载更多"
            };
            notes = notes.child(
                self.action("more-history", label, load, cx)
                    .disabled(self.store_busy()),
            );
        }
        Some(notes)
    }

    fn store_summary(&self, item: &Item) -> Div {
        let c = self.colors;
        let tile = self
            .store_images
            .icon(c, item, tile::ICON_DETAIL)
            .id("detail-icon")
            .role(Role::Image)
            .aria_label(item.name.clone());
        let title = heading(item.name.clone()).map(typography::detail_title);
        let info = column()
            .flex_1()
            .gap(space::XXS)
            .child(title)
            .when_some(item.author.as_deref().and_then(present), |el, name| {
                el.child(author(c, name))
            });
        let identity = row()
            .gap(drawer::IDENTITY_GAP)
            .child(tile)
            .child(info)
            .when_some(present(&item.version), |el, v| {
                el.child(
                    column()
                        .flex_shrink_0()
                        .items_end()
                        .gap(space::XXS)
                        .child(ui::version(c, item.installed.as_deref(), v))
                        .child(caption(c, format!("插件大小 {}", byte_size(item.size))))
                        .when_some(plugin_updated(item.published.as_deref()), |d, text| {
                            d.child(caption(c, text))
                        }),
                )
            });
        let mut tags = item
            .tags
            .iter()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("island"))
            .peekable();
        column()
            .gap(space::MD)
            .child(identity)
            .when_some(item.description.as_deref().and_then(present), |el, desc| {
                el.child(desc.to_owned())
            })
            .when(tags.peek().is_some(), |el| {
                el.child(
                    row()
                        .flex_wrap()
                        .gap(space::COMPACT)
                        .children(tags.map(|tag| {
                            if tag == THEME {
                                return theme_tag(c);
                            }
                            caption(c, tag.to_owned())
                                .max_w_full()
                                .px(drawer::TAG_X)
                                .py(space::XXS)
                                .rounded(radius::CONTROL)
                                .bg(c.hover)
                        })),
                )
            })
    }

    fn store_source_picker(&self, item: &Item, selected: Option<usize>, cx: &Context<Self>) -> Div {
        let (labels, urls): (Vec<SharedString>, Vec<_>) = item
            .sources
            .iter()
            .map(|s| (super::market::source_name(s, &item.sources), s.url.clone()))
            .unzip();
        let id = item.id.clone();
        let choose = cx.processor(move |p, index: usize, _, cx| {
            if let Some(url) = urls.get(index) {
                let action = Action::Choose {
                    id: id.clone(),
                    url: url.clone(),
                };
                p.send(Command::Store(action), cx);
            }
        });
        let sources = ui::combo(
            ui::key(("detail-source", &item.id)),
            "选择来源",
            labels,
            selected.unwrap_or(item.sources.len()),
            self.store_busy(),
            choose,
        );
        ui::group(self.colors).child(ui::setting(
            self.colors,
            "选择来源",
            Some("不同来源提供的同版本插件有差异。"),
            sources,
        ))
    }

    fn store_gallery(&self, item: &Item, cx: &Context<Self>) -> Option<Div> {
        let count = item.screenshots.len();
        let index = self.market.shot.min(count.checked_sub(1)?);
        let shot = &item.screenshots[index];
        let c = self.colors;
        let stage = self
            .store_images
            .screenshot(c, Some(shot))
            .aspect_ratio(drawer::SCREENSHOT_RATIO)
            .id("detail-shot")
            .role(Role::Image)
            .aria_label(present(&shot.alt).unwrap_or("插件截图").to_owned());

        let counter = LiveRegion::new("shot-count", format!("{} / {count}", index + 1))
            .flex_shrink_0()
            .map(typography::caption)
            .text_color(c.secondary);
        let bar = row().child(caption(c, shot.alt.clone()).flex_1());
        let bar = if count > 1 {
            let previous = (index + count - 1) % count;
            let next = (index + 1) % count;
            let arrow = |id: &'static str, glyph: &'static str, label: &'static str, target| {
                ui::icon_button(id, glyph, label)
                    .on_click(cx.listener(move |p, _, _, cx| p.set_shot(target, cx)))
            };
            bar.child(arrow("shot-prev", "\u{e76b}", "上一张截图", previous))
                .child(counter)
                .child(arrow("shot-next", "\u{e76c}", "下一张截图", next))
        } else {
            bar.child(counter)
        };
        Some(
            column()
                .gap(space::XS)
                .flex_shrink_0()
                .child(stage)
                .child(bar),
        )
    }
}

// 只解释商店静态正文的行首标记；连续代码和引用共用一个块，保留内部缩进。
fn blocks(text: &str) -> impl Iterator<Item = (&'static str, String)> + '_ {
    let mut lines = text.lines().peekable();
    std::iter::from_fn(move || {
        let line = lines.next()?;
        let prefix = ["# ", "### ", "│ ", "    "]
            .into_iter()
            .find(|p| line.starts_with(*p))
            .unwrap_or("");
        let mut block = line[prefix.len()..].to_owned();
        if matches!(prefix, "│ " | "    ") {
            while let Some(next) = lines.next_if(|s| s.starts_with(prefix)) {
                block.push('\n');
                block.push_str(&next[prefix.len()..]);
            }
        }
        Some((prefix, block))
    })
}

fn introduction(c: Colors, text: &str) -> Div {
    column()
        .gap(space::COMPACT)
        .children(blocks(text).map(|(prefix, text)| {
            match prefix {
                "# " => heading(text),
                "### " => div().font_weight(typography::STRONG).child(text),
                "│ " => div()
                    .border_l(stroke::STRONG)
                    .border_color(c.line)
                    .pl(space::INSET)
                    .text_color(c.secondary)
                    .child(text),
                "    " => div()
                    .font_family(typography::FONTS.mono)
                    .text_size(typography::CODE)
                    .rounded(radius::CONTROL)
                    .p(space::INSET)
                    .bg(c.hover)
                    .child(text),
                _ => div().child(text),
            }
        }))
}

#[test]
fn static_blocks_preserve_indentation_and_list_text() {
    let mut parts = blocks("# 标题\n### 用法\n│ 甲\n│ 乙\n    x\n      y\n• 列表");
    for (mark, text) in [
        ("# ", "标题"),
        ("### ", "用法"),
        ("│ ", "甲\n乙"),
        ("    ", "x\n  y"),
        ("", "• 列表"),
    ] {
        assert_eq!(parts.next(), Some((mark, text.to_owned())));
    }
    assert!(parts.next().is_none());
}

#[gpui::test]
fn import_preview_announces_status_and_errors(cx: &mut gpui::TestAppContext) {
    struct Preview;
    impl Render for Preview {
        fn render(&mut self, w: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let files = [
                (Status::Update, "update"),
                (Status::Install, ""),
                (Status::Busy, "busy"),
                (Status::Conflict, "conflict"),
            ]
            .map(|(status, ticket)| Item {
                name: "时钟".into(),
                source: format!("{ticket}.island"),
                error: (status == Status::Conflict).then(|| "同版本的包有差异".into()),
                ticket: ticket.into(),
                status,
                ..Default::default()
            });
            let c = Colors::new(false, None);
            let (list, tickets, _) = import_list(c, &StoreImages::default(), &files, false, w);
            assert_eq!(tickets, ["update"]);
            list
        }
    }
    let (_, cx) = cx.add_window_view(|_, _| Preview);
    cx.simulate_accessibility_activation();
    cx.update(|w, cx| {
        w.draw(cx).clear(cx);
        let tree = w.debug_a11y_tree_json().unwrap();
        assert!(tree.contains("本地插件包"));
        assert!(tree.contains("时钟，update.island，待更新"));
        assert!(tree.contains("时钟，conflict.island，有冲突，同版本的包有差异"));
    });
}
