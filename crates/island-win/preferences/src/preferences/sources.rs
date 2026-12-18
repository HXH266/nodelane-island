use super::{Command, Panel, ui::*};
use gpui::{prelude::*, *};
use gpui_component::{
    Disableable,
    button::ButtonVariants,
    input::{InputEvent, InputState},
    live_region::LiveRegion,
};
use island_core::prefs::store::{Action, Source};
use std::cell::OnceCell;

#[derive(Default)]
pub(super) struct Sources {
    draft: Option<Draft>,
    // 保存回包没有窗口参数；让列表和表单的主按钮共用焦点，撤下输入框时仍留在浮层内。
    primary: OnceCell<FocusHandle>,
}

impl Sources {
    pub fn editing(&self) -> bool {
        self.draft.is_some()
    }
}

struct Draft {
    previous: Option<Source>,
    name: Entity<InputState>,
    url: Entity<InputState>,
    touched: [bool; 2],
}

impl Draft {
    fn errors(&self, sources: &[Source], cx: &App) -> [Option<&'static str>; 2] {
        let name = self.name.read(cx).value();
        let name = name.trim();
        let name_error = if name.is_empty() {
            Some("请填写插件源名称")
        } else if name.contains(char::is_control) {
            Some("名称不能包含控制字符")
        } else {
            None
        };
        let url = self.url.read(cx).value();
        [
            name_error,
            url_error(url.trim(), self.previous.as_ref(), sources),
        ]
    }

    fn conflict(&self, sources: &[Source]) -> bool {
        self.previous.as_ref().is_some_and(|s| !sources.contains(s))
    }
}

fn url_error(url: &str, previous: Option<&Source>, sources: &[Source]) -> Option<&'static str> {
    if url.is_empty() {
        return Some("请填写插件源地址");
    }
    let Some((scheme, rest)) = url.split_once("://") else {
        return Some("请填写完整的插件源地址");
    };
    let (scheme, port) = if scheme.eq_ignore_ascii_case("https") {
        ("https", ":443")
    } else if scheme.eq_ignore_ascii_case("http") {
        ("http", ":80")
    } else {
        return Some("请使用 HTTPS，回环开发地址可用 HTTP");
    };
    // 快照以完整索引为键。根站、命名源及其索引是同一地址，最终校验和连接测试交给商店。
    let (host, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let host = host.strip_suffix(port).unwrap_or(host);
    if host.is_empty() {
        return Some("请填写完整的插件源地址");
    }
    if url.contains(['@', '?', '#', '\\']) || url.contains(char::is_whitespace) {
        return Some("地址不能包含空格、凭据、查询参数或片段");
    }
    let path = path.strip_suffix('/').unwrap_or(path);
    let prefix = path.strip_suffix("/v3/index.json").unwrap_or(path);
    let index = format!(
        "{scheme}://{}{prefix}/v3/index.json",
        host.to_ascii_lowercase()
    );
    sources
        .iter()
        .any(|s| s.url == index && previous.is_none_or(|old| old.url != s.url))
        .then_some("该插件源地址已存在")
}

impl Panel {
    pub(super) fn source_saved(&mut self) {
        self.market.sources.draft = None;
    }

    fn sources_locked(&self) -> bool {
        self.store_busy() || self.snapshot.config_error.is_some()
    }

    fn edit_source(&mut self, previous: Option<Source>, w: &mut Window, cx: &mut Context<Self>) {
        if self.sources_locked() {
            return;
        }
        // 只在开始编辑时复制快照；刷新、断网和写入失败都不重建输入框。
        let mut input = |value: Option<&String>, hint: &'static str| {
            cx.new(|cx| {
                InputState::new(w, cx)
                    .default_value(value.cloned().unwrap_or_default())
                    .placeholder(hint)
            })
        };
        let name = input(previous.as_ref().map(|s| &s.name), "插件源名称");
        let url = input(
            previous.as_ref().map(|s| &s.url),
            "https://example.org/v3/index.json",
        );
        for (i, field) in [&name, &url].into_iter().enumerate() {
            cx.subscribe_in(field, w, move |p, input, event: &InputEvent, w, cx| {
                let Some(draft) = &mut p.market.sources.draft else {
                    return;
                };
                if input != [&draft.name, &draft.url][i] {
                    return;
                }
                match event {
                    InputEvent::Change | InputEvent::Blur => {
                        draft.touched[i] = true;
                        cx.notify();
                    }
                    InputEvent::PressEnter { shift: false, .. }
                        if !input.read(cx).is_composing() =>
                    {
                        if i == 0 {
                            cx.focus_view(&draft.url, w);
                        } else {
                            p.save_source(w, cx);
                        }
                    }
                    _ => {}
                }
            })
            .detach();
        }
        cx.focus_view(&name, w);
        self.market.sources.draft = Some(Draft {
            previous,
            name,
            url,
            touched: [false; 2],
        });
        cx.notify();
    }

    fn save_source(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.sources_locked() {
            return;
        }
        let state = &mut self.market.sources;
        let Some(draft) = &mut state.draft else {
            return;
        };
        let sources = &self.snapshot.store.sources;
        if draft.name.read(cx).is_composing()
            || draft.url.read(cx).is_composing()
            || draft.conflict(sources)
        {
            return;
        }
        // 回车与点击都按提交当下的输入和源列表重新检查，不能复用上次绘制的可用状态。
        if let Some(i) = draft.errors(sources, cx).iter().position(Option::is_some) {
            draft.touched = [true; 2];
            cx.focus_view([&draft.name, &draft.url][i], w);
            cx.notify();
            return;
        }
        let action = Action::SaveSource {
            previous: draft.previous.as_ref().map(|s| s.url.clone()),
            source: Source {
                name: draft.name.read(cx).value().trim().to_owned(),
                url: draft.url.read(cx).value().trim().to_owned(),
                enabled: draft.previous.as_ref().is_none_or(|s| s.enabled),
            },
        };
        state.primary.get_or_init(|| cx.focus_handle()).focus(w, cx);
        self.send(Command::Store(action), cx);
    }

    fn source_card(&self, source: &Source, cx: &Context<Self>) -> Stateful<Div> {
        let c = self.colors;
        let locked = self.sources_locked();
        let id = key(&source.url);
        let url = source.url.clone();
        let edit = source.clone();
        let remove = source.clone();
        let label = format!("插件源「{}」{}", source.name, source.url);
        let status = if source.enabled {
            "已启用"
        } else {
            "已停用"
        };
        let controls = row()
            .child(heading(source.name.clone()).flex_1().truncate())
            .child(caption(c, status))
            .child(toggle(
                ("enable-source", id),
                format!("启用{label}"),
                source.enabled,
                locked,
                cx.listener(move |p, enabled, _, cx| {
                    if !p.sources_locked() {
                        p.send(
                            Command::Store(Action::EnableSource(url.clone(), *enabled)),
                            cx,
                        );
                    }
                }),
            ))
            .child(
                button(("edit-source", id), "编辑")
                    .accessibility_label(format!("编辑{label}"))
                    .disabled(locked)
                    .on_click(
                        cx.listener(move |p, _, w, cx| p.edit_source(Some(edit.clone()), w, cx)),
                    ),
            )
            .child(
                button(("remove-source", id), "移除")
                    .accessibility_label(format!("移除{label}"))
                    .disabled(locked)
                    .on_click(cx.listener(move |p, _, w, cx| {
                        if !p.sources_locked() {
                            p.confirm(
                                format!("移除插件源「{}」？", remove.name),
                                format!(
                                    "{}\n移除后将不再从此源发现和下载插件。已安装的插件会保留。",
                                    remove.url
                                ),
                                "移除",
                                Command::Store(Action::RemoveSource(remove.url.clone())),
                                w,
                                cx,
                            );
                        }
                    })),
            );
        card(c)
            .id(("source", id))
            .child(controls)
            .child(caption(c, source.url.clone()).whitespace_normal())
            .when_some(
                self.snapshot.store.source_errors.get(&source.url),
                |el, reason| el.child(info_bar(c, Severity::Warning, reason.clone())),
            )
    }

    pub(super) fn source_drawer(&self, cx: &Context<Self>) -> Drawer {
        let c = self.colors;
        let store = &self.snapshot.store;
        let state = &self.market.sources;
        let primary = state.primary.get_or_init(|| cx.focus_handle());
        let locked = self.sources_locked();
        let busy = self.store_busy();
        let mut body = column()
            .w_full()
            .when_some(self.snapshot.config_error.as_ref(), |el, reason| {
                el.child(info_bar(
                    c,
                    Severity::Error,
                    format!("配置暂时无法写入：{reason}"),
                ))
            })
            .when_some(store.error.as_ref(), |el, error| {
                el.child(info_bar(c, Severity::Error, error.clone()))
            });
        let mut footer = row().w_full().justify_end().when(busy, |el| {
            el.child(
                LiveRegion::new("source-busy", "正在处理…")
                    .text_color(c.secondary)
                    .flex_1(),
            )
        });
        if let Some(draft) = &state.draft {
            let errors = draft.errors(&store.sources, cx);
            let conflict = !busy && draft.conflict(&store.sources);
            if conflict {
                body = body.child(info_bar(
                    c,
                    Severity::Error,
                    "插件源已更改或移除，请取消后重新编辑。",
                ));
            }
            let mut form = card(c);
            for (i, (label, input)) in [("名称", &draft.name), ("地址（URL）", &draft.url)]
                .into_iter()
                .enumerate()
            {
                let error = errors[i].filter(|_| draft.touched[i] && !busy);
                form = form.child(
                    focus_target(column())
                        .w_full()
                        .child(label)
                        .child(text_box(input, label).w_full().disabled(locked))
                        .when_some(error, |el, message| {
                            el.child(
                                LiveRegion::new(("source-error", i), message)
                                    .text_color(c.danger)
                                    .map(typography::caption),
                            )
                        }),
                );
            }
            let (title, trust) = if draft.previous.is_some() {
                (
                    "编辑插件源",
                    "更改地址会替换原插件源。请确认你信任新地址提供的插件。",
                )
            } else {
                (
                    "添加插件源",
                    "添加即信任。此源可提供新插件和已安装插件的更新，请确认来源可靠。",
                )
            };
            body = body
                .child(section(title, form))
                .child(info_bar(c, Severity::Info, trust));
            footer = footer
                .child(
                    button("save-source", "测试并保存")
                        .primary()
                        .track_focus(primary)
                        .disabled(locked || conflict || errors.iter().any(Option::is_some))
                        .on_click(cx.listener(|p, _, w, cx| p.save_source(w, cx))),
                )
                .child(
                    button("cancel-source", "取消")
                        .disabled(busy)
                        .on_click(cx.listener(|p, _, w, cx| {
                            let state = &mut p.market.sources;
                            state.draft = None;
                            state.primary.get_or_init(|| cx.focus_handle()).focus(w, cx);
                            cx.notify();
                        })),
                );
        } else {
            body = body.child(info_bar(
                c,
                Severity::Info,
                "添加即信任。停用或移除插件源只影响后续发现和下载，已安装的插件会保留。",
            ));
            if store.sources.is_empty() {
                body = body.child(empty(c, "\u{e774}", "尚未添加插件源"));
            } else {
                body = body.children(store.sources.iter().map(|s| self.source_card(s, cx)));
            }
            if !store.source_errors.is_empty() || store.error.is_some() {
                let refresh = Command::Store(Action::RefreshAll);
                footer = footer.child(
                    self.action("refresh-sources", "刷新", refresh, cx)
                        .disabled(locked),
                );
            }
            footer = footer
                .child(
                    button("add-source", "添加插件源")
                        .primary()
                        .track_focus(primary)
                        .disabled(locked)
                        .on_click(cx.listener(|p, _, w, cx| p.edit_source(None, w, cx))),
                )
                .child(
                    button("close-sources", "关闭")
                        .on_click(cx.listener(|p, _, w, cx| p.close_drawer(w, cx))),
                );
        }
        Drawer {
            title: "插件源",
            body,
            footer: Some(footer),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Source, url_error};

    #[test]
    fn address_is_unique_across_index_aliases_but_not_names() {
        let sources = [
            "https://example.org/v3/index.json",
            "https://example.org/feeds/lab/v3/index.json",
        ]
        .map(|url| Source {
            name: "同名".into(),
            url: url.into(),
            enabled: false,
        });
        let root = "HTTPS://Example.Org:443/";
        assert!(url_error("", None, &sources).is_some());
        assert!(url_error(root, None, &sources).is_some());
        assert!(url_error(root, Some(&sources[0]), &sources).is_none());
        assert!(url_error("https://example.org/feeds/lab", Some(&sources[0]), &sources).is_some());
        assert!(url_error("https://example.org/feeds/new", None, &sources).is_none());
    }
}
