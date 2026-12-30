use super::market::Market;
use super::{
    Command, Service, Snapshot, Target,
    form::Fields,
    navigation::{Detail, Leave},
    preview::Previews,
    service::Images,
    shortcuts::Shortcuts,
    store_image::StoreImages,
    ui::*,
};
use gpui::{prelude::*, *};
use gpui_component::{
    Disableable,
    button::{Button, ButtonVariants},
    slider::{SliderEvent, SliderState},
};
use island_core::{
    activity::ChannelId,
    prefs::{
        store::{Action, Catalog},
        window::{AppUpdate, Open},
    },
};
use std::{
    collections::{HashSet, VecDeque},
    rc::Weak,
    sync::Arc,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Page {
    Overview,
    Channels,
    Store,
    Plugins,
    Environment,
    Shortcuts,
    About,
}

impl Page {
    const ALL: [(Self, &'static str, &'static str); 7] = [
        (Self::Environment, "首页", "\u{e80f}"),
        (Self::Overview, "停靠管理", "\u{e8a9}"),
        (Self::Channels, "通知与提醒", "\u{ea8f}"),
        (Self::Shortcuts, "快捷键", "\u{e765}"),
        (Self::Store, "插件商店", "\u{e719}"),
        (Self::Plugins, "已安装插件", "\u{eca5}"),
        (Self::About, "关于", "\u{e946}"),
    ];
}

pub(super) struct Panel {
    pub service: Service,
    // 直达可能等待插件回执，菜单焦点跟随这一次请求一起替换或取消。
    pub target: Option<(Target, Option<FocusHandle>)>,
    ready: bool,
    pub detail: Option<Detail>,
    pub plugin_focus: Option<(Arc<str>, FocusHandle)>,
    pub leaving: Option<Leave>,
    pub confirming_leave: Weak<Leave>,
    pub cancel_sent: Option<(u64, u64)>,
    pub received: u64,
    pub channel_target: Option<ChannelId>,
    pub channel_kind: usize,
    pub channel_plugin: Option<Arc<str>>,
    pub volume: Entity<SliderState>,
    pub snapshot: Arc<Snapshot>,
    pub images: Images,
    pub fields: Fields,
    pub previews: Previews,
    pub page: Page,
    pub developers: super::developers::Developers,
    pub home_preview: Option<ChannelId>,
    pub colors: Colors,
    pub system_reduced: bool,
    pub reduced: bool,
    pub focus: FocusHandle,
    pub scroll: ScrollHandle,
    pub plugin_scroll: ScrollHandle,
    visible_channels: Vec<ChannelId>,
    pub store_images: StoreImages,
    pub submitted: HashSet<u64>,
    tracking_channels: bool,
    pub error: Option<Arc<str>>,
    // 换批时宿主会释放上一批本地结果，未关闭的提示须保留原票据和原因。
    pub install_errors: VecDeque<(String, SharedString)>,
    pub store_request: Option<(u64, Action)>,
    install_requests: Vec<Action>,
    check_request: Option<u64>,
    update_serial: u64,
    install_serial: u64,
    pub market: Market,
    pub shortcuts: Shortcuts,
    pub picking: bool,
    message: Option<(String, Task<()>)>,
    #[cfg(test)]
    pub sample: Option<super::tests::Sample>,
}

fn has_card(catalog: &Catalog, ticket: &str) -> bool {
    let mut cards = catalog.items.iter().chain(&catalog.updates);
    cards.any(|item| item.ticket == ticket)
}

impl Panel {
    pub fn new(
        service: Service,
        target: Target,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        let volume = cx.new(|_| {
            SliderState::new()
                .max(100.)
                .step(1.)
                .default_value(f32::from(island_core::prefs::AlertSound::default().volume))
        });
        cx.subscribe(&volume, |p, _, event: &SliderEvent, cx| {
            // 拖动时只更新百分比，松手或键盘步进完成才持久化。
            if let SliderEvent::Release(value) = event {
                p.send(Command::SoundVolume(value.start().round() as u8), cx);
            }
            cx.notify();
        })
        .detach();
        focus.focus(window, cx);
        // 录制行或返回的插件卡片可能被撤下。只接回仍指向旧控件的焦点，保留用户的新选择。
        cx.on_focus_lost(window, |p, w, cx| {
            if p.shortcuts.focus.is_focused(w)
                || p.plugin_focus
                    .as_ref()
                    .is_some_and(|(_, f)| f.is_focused(w))
            {
                p.focus.focus(w, cx);
            }
        })
        .detach();
        cx.observe_keystrokes(|_, event, w, cx| {
            if event.keystroke.key == "tab" {
                w.dispatch_action(Box::<Reveal>::default(), cx);
            }
        })
        .detach();
        cx.observe_window_bounds(window, |_, w, _| {
            w.on_next_frame(|w, cx| w.dispatch_action(Box::<Reveal>::default(), cx));
        })
        .detach();
        cx.observe_window_visibility(window, |p, visibility, w, cx| {
            // 最小化后平台可能不再排版，不能靠下一帧把请求和预览纹理清空。
            if !visibility.is_visible() {
                p.watch_channels(Vec::new(), cx);
                p.store_images.finish(w, cx);
                p.previews.begin(w);
                if let Err(e) = p.previews.finish(&p.service, w) {
                    p.error = Some(e.to_string().into());
                }
            }
            cx.notify();
        })
        .detach();
        Self {
            service,
            snapshot: Arc::default(),
            target: Some((target, None)),
            ready: false,
            detail: None,
            plugin_focus: None,
            leaving: None,
            confirming_leave: Weak::new(),
            cancel_sent: None,
            received: 0,
            channel_target: None,
            channel_kind: 0,
            channel_plugin: None,
            volume,
            colors: observe_system(window, cx),
            system_reduced: crate::native::reduced_motion().unwrap_or(false),
            reduced: false,
            images: Images::default(),
            previews: Previews::default(),
            fields: Fields::default(),
            page: Page::Environment,
            developers: Default::default(),
            home_preview: None,
            focus,
            scroll: ScrollHandle::new(),
            plugin_scroll: ScrollHandle::new(),
            visible_channels: Vec::new(),
            store_images: StoreImages::default(),
            submitted: HashSet::new(),
            tracking_channels: false,
            error: None,
            install_errors: VecDeque::new(),
            store_request: None,
            install_requests: Vec::new(),
            check_request: None,
            update_serial: 0,
            install_serial: 0,
            market: Market::new(window, cx),
            shortcuts: Shortcuts::new(window, cx),
            picking: false,
            message: None,
            #[cfg(test)]
            sample: None,
        }
    }

    fn watch_channels(&mut self, ids: Vec<ChannelId>, cx: &mut Context<Self>) {
        if ids != self.visible_channels
            && self
                .post(Command::VisibleChannels(ids.clone()), cx)
                .is_some()
        {
            self.visible_channels = ids;
        }
    }

    pub fn channel_grid(
        &mut self,
        grid: Div,
        ids: Vec<Option<ChannelId>>,
        cx: &Context<Self>,
    ) -> Div {
        self.tracking_channels = true;
        let weak = cx.weak_entity();
        // 渠道预览以最终裁剪结果为准，文字换行和窗口缩放都不靠估计行高。
        grid.on_children_prepainted(move |bounds, w, cx| {
            let clip = w.content_mask().bounds;
            let visible = bounds
                .iter()
                .zip(&ids)
                .filter(|(rect, _)| w.is_visible() && clip.intersects(rect))
                .filter_map(|(_, id)| id.clone())
                .collect();
            let _ = weak.update(cx, |p, cx| p.watch_channels(visible, cx));
        })
    }

    pub fn send(&mut self, command: Command, cx: &mut Context<Self>) {
        self.post(command, cx);
    }

    pub fn post(&mut self, command: Command, cx: &mut Context<Self>) -> Option<u64> {
        let install = matches!(command, Command::InstallUpdate(_));
        let update = install
            || matches!(
                command,
                Command::CheckUpdate
                    | Command::DownloadUpdate(_)
                    | Command::CancelDownload(_)
                    | Command::UpdateOnExit(..)
            );
        if update
            && (self.update_pending()
                || self.snapshot.environment.update.busy()
                    && !matches!(command, Command::CancelDownload(_)))
        {
            return None;
        }
        // 按钮按会话和动作去重；连续编辑经表单单独投递，不丢后一次输入。
        let discrete = if let Command::Action { session, event } = &command {
            let id = key((session, &event.id));
            if self.submitted.contains(&id) {
                return None;
            }
            Some(id)
        } else {
            None
        };
        let request = match &command {
            Command::Store(action) if !action.quiet() => {
                let blocked = match action {
                    Action::Discover(..) | Action::More => self.search_busy(),
                    // 启动检查期间仍可接受外部导入，先显示读取状态。
                    Action::Import(_) => self.store_request.is_some(),
                    Action::ShowScreenshots(_)
                    | Action::AutoUpdate(_)
                    | Action::PluginAutoUpdate(..) => self.store_toggle_locked(),
                    _ => self.store_busy(),
                };
                if blocked {
                    return None;
                }
                Some(match action {
                    // 路径随原命令发出，窗口只跟踪读取状态。
                    Action::Import(_) => Action::Import(Vec::new()),
                    _ => action.clone(),
                })
            }
            _ => None,
        };
        let serial = self
            .service
            .send(command)
            .map_err(|error| {
                self.error = Some(error.to_string().into());
                cx.notify();
            })
            .ok()?;
        if update {
            self.update_serial = serial;
            if install {
                self.install_serial = serial;
            }
            cx.notify();
        }
        if let Some(id) = discrete {
            self.submitted.insert(id);
            cx.notify();
        }
        if let Some(action) = request {
            let tickets = action.install_tickets();
            if !tickets.is_empty() {
                // 重试覆盖旧回执，有卡片的错误就地展示，其余提示仍须逐条关闭。
                self.install_errors.retain(|(ticket, _)| {
                    !tickets.contains(ticket) && !has_card(&self.snapshot.store, ticket)
                });
            }
            self.message = None;
            if matches!(action, Action::Refresh | Action::RefreshAll) {
                self.check_request = Some(serial);
            } else {
                self.store_request = Some((serial, action));
            }
            cx.notify();
        }
        Some(serial)
    }

    pub fn store_busy(&self) -> bool {
        self.search_busy() || self.check_request.is_some() || self.snapshot.store.checking
    }

    pub fn store_toggle_locked(&self) -> bool {
        // 后台检查和下载不阻塞偏好写入；回执前不能覆盖在途的商店请求。
        self.snapshot.config_error.is_some() || self.store_request.is_some()
    }

    pub fn installing_selected(&self) -> bool {
        matches!(self.store_request, Some((_, Action::InstallSelected(_))))
            || self
                .install_requests
                .iter()
                .any(|a| matches!(a, Action::InstallSelected(_)))
    }

    pub fn search_busy(&self) -> bool {
        // 等全源检查先发布重置后的筛选，不能把旧来源的搜索词发到其他源。
        self.store_request.is_some()
            || self.snapshot.store.busy
            || self.check_request.is_some() && !self.snapshot.store.checking
    }

    pub fn update_pending(&self) -> bool {
        // 只拦截回执前的连击；收到下载快照后即可取消。
        self.update_serial > self.received
    }

    pub fn installing(&self) -> bool {
        self.install_serial > self.received
            || matches!(self.snapshot.environment.update, AppUpdate::Installing)
    }

    pub fn completed(&mut self, message: String, cx: &mut Context<Self>) {
        // 仅完成回执短暂显示。替换时取消旧任务，不能提前关掉后一条通知。
        let expire = cx.background_executor().timer(control::NOTICE_LIFETIME);
        self.message = Some((
            message,
            cx.spawn(async move |weak, cx| {
                expire.await;
                let _ = weak.update(cx, |p, cx| {
                    p.message = None;
                    cx.notify();
                });
            }),
        ));
        cx.notify();
    }

    pub fn pick(&mut self, kind: Pick, w: &Window, cx: &mut Context<Self>) {
        if self.picking {
            return;
        }
        self.picking = true;
        cx.notify();
        cx.spawn_in(w, async move |weak, cx| {
            let result = pick_files(kind.clone()).await;
            let _ = weak.update_in(cx, |p, w, cx| {
                p.picking = false;
                cx.notify();
                let paths = result.unwrap_or_else(|error| {
                    p.error = Some(error.into());
                    Vec::new()
                });
                match (kind, paths.as_slice()) {
                    (Pick::Package, [_, ..]) => p.refresh(Some(Target::Import(paths)), w, cx),
                    (Pick::Sound(id), [path]) if p.snapshot.config_error.is_none() => {
                        p.send(Command::ImportSound(id, path.clone()), cx)
                    }
                    (Pick::Application(mode), [path])
                        if p.page == Page::Environment && p.snapshot.config_error.is_none() =>
                    {
                        // 白名单跨安装目录生效，偏好进程只向宿主传文件名。
                        match path.file_name().and_then(|s| s.to_str()) {
                            Some(name) => p.send(Command::AllowApp(mode, name.into(), true), cx),
                            None => p.error = Some("无法读取应用文件名".into()),
                        }
                    }
                    _ => {}
                }
            });
        })
        .detach();
    }

    // Windows 只在进入时给路径，交给 GPUI 持有并在取消时释放。
    fn package_drop(cx: &Context<Self>) -> impl IntoElement {
        let mut drop = Interactivity::new();
        drop.on_drop(cx.listener(|p, files: &ExternalPaths, w, cx| {
            if let Some(target) = crate::native::dropped_packages(files.paths()) {
                p.refresh(Some(target), w, cx);
            }
        }));
        canvas(
            |bounds, w, _| w.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |bounds, hit, w, cx| {
                // Tab 或浮层会抑制悬停。只为本次松手恢复命中，on_drop 仍按类型分发。
                drop.on_mouse_up_out(MouseButton::Left, move |_, w, cx| {
                    if cx.has_active_drag() {
                        w.capture_pointer(hit.id);
                    }
                });
                drop.paint(None, None, bounds, Some(&hit), w, cx, |_, _, _| {});
            },
        )
        .absolute()
        .inset_0()
    }

    pub fn action(
        &self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        command: Command,
        cx: &Context<Self>,
    ) -> Button {
        button(id, label)
            .on_click(cx.listener(move |panel, _, _, cx| panel.send(command.clone(), cx)))
    }

    pub fn confirm(
        &mut self,
        title: String,
        message: String,
        accept: &'static str,
        command: Command,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let panel = cx.weak_entity();
        confirm(
            title,
            message,
            accept,
            move |_, cx| {
                let _ = panel.update(cx, |p, cx| p.send(command.clone(), cx));
            },
            w,
            cx,
        );
    }

    pub fn refresh(&mut self, request: Option<Target>, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(target) = request {
            w.activate_window();
            // 窗口仍在等插件回执时，新唤起取代待执行的关窗；直达仍经 route_target 等待提交。
            if matches!(self.leaving, Some(Leave::Close))
                || target != Target::Home && matches!(self.leaving, Some(Leave::Page(_)))
            {
                self.leaving = None;
                cx.notify();
            }
            if target != Target::Home {
                self.target = Some((target, None));
            }
        }
        if let Some((serial, next, images)) = self.service.take() {
            self.received = serial;
            self.fields.acknowledge(serial);
            // 离线插件没有会话 ID。换源、换代、锁写也必须在下一次排版前处理密钥。
            fn origin(s: &Snapshot) -> Option<(&str, &std::path::Path)> {
                let id = s.detail.as_ref()?;
                let p = s.plugins.iter().find(|p| p.id == *id)?;
                Some((&p.origin, &p.source))
            }
            if self.snapshot.detail != next.detail
                || self.snapshot.session.as_ref().map(|s| s.id)
                    != next.session.as_ref().map(|s| s.id)
                || origin(&self.snapshot) != origin(&next)
            {
                self.discard_fields(w, cx);
            } else {
                self.fields.revoke_secrets(&next, w, cx);
            }
            let failure = next.error.as_ref().filter(|error| {
                self.snapshot
                    .error
                    .as_ref()
                    .is_none_or(|e| !Arc::ptr_eq(e, error))
            });
            if let Some(error) = failure {
                self.error = Some(error.clone());
            } else if next.error.is_none()
                && let Some(old) = &self.snapshot.error
            {
                // 重试成功时只撤下宿主已清除的那条回执，保留后来出现的本地错误。
                self.error.take_if(|shown| Arc::ptr_eq(shown, old));
            }
            // 序号只确认转交。搜索可先于更新检查完成，不能互相消费回执。
            let checked = self
                .check_request
                .take_if(|id| serial >= *id && !next.store.checking && !next.store.busy);
            let delivered = self
                .store_request
                .take_if(|(id, _)| serial >= *id && !next.store.busy);
            let accepted = next.store.error.is_none();
            let store_finished = delivered.is_some() || checked.is_some();
            let old = self.snapshot.session.as_ref();
            let session = next.session.as_ref();
            let replaced = old.is_some_and(|s| session.is_none_or(|new| s.id != new.id));
            let session_error = session.and_then(|s| s.error.as_ref());
            let silent_replacement = replaced && failure.is_none() && session_error.is_none();
            let rejected = failure.is_some()
                || session_error.is_some_and(|error| {
                    old.and_then(|s| s.error.as_ref())
                        .is_none_or(|e| !Arc::ptr_eq(e, error))
                });
            self.images.replace(images, w);
            self.ready = true;
            let previous = self.snapshot.store.clone();
            if previous.filter != next.store.filter || previous.sources != next.store.sources {
                self.market.reset_search(w, cx);
            }
            let volume = next.environment.alert_sound.volume;
            if self.snapshot.environment.alert_sound.volume != volume || failure.is_some() {
                self.volume
                    .update(cx, |slider, cx| slider.set_value(f32::from(volume), w, cx));
            }
            self.snapshot = Arc::new(next);
            self.receive_hotkey(w, cx);
            // 安装期间重开窗口也停在「关于」，避免宿主退出时丢失新草稿。
            if self.installing() {
                self.page = Page::About;
                self.developers.active = false;
            }
            let draft = self.draft().map(|(id, d)| (id, d.draft_id));
            if draft.is_none() {
                self.cancel_sent = None;
            }
            // 等待和确认只允许已同意放弃的原草稿。拒绝或换会话还要撤销同轮收到的直达。
            let waiting = self.leaving.is_some() || self.confirming_leave.strong_count() != 0;
            let new_draft = waiting && draft != self.cancel_sent;
            let redirect = self.detail.is_some() && self.target.is_some();
            if new_draft || (waiting || redirect) && (rejected || replaced) {
                if silent_replacement {
                    self.error = Some("插件会话已更改，请确认设置后重试。".into());
                }
                self.leaving = None;
                self.target = None;
                self.confirming_leave = Weak::new();
            }
            if !self.pending_actions() {
                self.submitted.clear();
            }
            if let Some(leave) = self.leaving
                && !self.pending_actions()
            {
                self.leaving = None;
                // 直达借用返回态等回执。留到末尾按最新目标和草稿重新路由，不能先撤销会话。
                if self.target.is_none() || !matches!(leave, Leave::Back) {
                    self.finish_leave(leave, w, cx);
                }
            }
            if checked.is_some()
                && accepted
                && self.snapshot.store.source_errors.is_empty()
                && self.snapshot.store.check_errors.is_empty()
            {
                self.completed("已检查更新".into(), cx);
            }
            // 过期票据会让整批报错，已受理的下载仍须等回执。
            if let Some((_, action)) = delivered
                && (accepted || !action.install_tickets().is_empty())
            {
                self.install_requests.push(action);
            }
            let pending =
                |ticket: &String| self.snapshot.store.installing.values().any(|t| t == ticket);
            let actions: Vec<_> = self
                .install_requests
                .extract_if(.., |action| !action.install_tickets().iter().any(pending))
                .collect();
            for action in actions {
                let catalog = &self.snapshot.store;
                let results = &catalog.install_results;
                let installed = |ticket: &String| matches!(results.get(ticket), Some(Ok(())));
                let tickets = action.install_tickets();
                // 本地失败已在预览中逐项提示；关闭或换批后才需要窗口提示。
                let preview = self.market.store_open()
                    && !catalog.imports.is_empty()
                    && self.target.is_none();
                let success = match action {
                    Action::Install(ticket) => {
                        let item = catalog
                            .detail
                            .iter()
                            .chain(&catalog.items)
                            .chain(&catalog.updates)
                            // 更新完成后，列表可能只剩先前失败的另一个插件。用原票据标明完成对象。
                            .chain(&previous.updates)
                            .chain(&previous.detail)
                            .chain(&previous.items)
                            .find(|i| i.ticket == ticket);
                        match results.get(&ticket) {
                            Some(Ok(())) => Some(item.map_or_else(
                                || "插件已安装".into(),
                                |i| format!("已安装 {} {}", i.name, i.version),
                            )),
                            Some(Err(reason)) => {
                                self.install_errors.push_back((ticket, reason.into()));
                                None
                            }
                            _ => None,
                        }
                    }
                    Action::Uninstall { id, .. } if !catalog.managed.contains(&id) => {
                        Some("已卸载插件".into())
                    }
                    Action::UninstallSelected(ids, _) => {
                        Some(format!("已卸载 {} 个插件", ids.len()))
                    }
                    Action::SaveSource { .. } => {
                        self.source_saved();
                        Some("已保存插件源".into())
                    }
                    Action::Discover(query, _, sort) => {
                        self.market.searched(&query, sort);
                        None
                    }
                    Action::Choose { .. } => {
                        self.market.shot = 0;
                        self.market.history = false;
                        None
                    }
                    Action::RemoveSource(_) => Some("已移除插件源".into()),
                    // 部分失败时保留底栏和卡片错误，不能用完成通知盖过重试提示。
                    Action::InstallSelected(_) | Action::InstallLocal(_)
                        if tickets.iter().all(installed) =>
                    {
                        // 下载期间可能另有勾选或提交，旧批次完成不能关闭新选择。
                        if matches!(action, Action::InstallSelected(_))
                            && !self.installing_selected()
                            && self
                                .market
                                .welcome
                                .as_ref()
                                .is_some_and(|selected| selected.iter().all(installed))
                        {
                            self.skip_welcome(w, cx);
                        }
                        Some(format!("已安装 {} 个插件", tickets.len()))
                    }
                    Action::UpdateAll(_) if tickets.iter().all(installed) => {
                        Some(format!("已更新 {} 个插件", tickets.len()))
                    }
                    Action::InstallLocal(_) if preview => None,
                    Action::InstallSelected(tickets)
                    | Action::InstallLocal(tickets)
                    | Action::UpdateAll(tickets) => {
                        // 换搜索或移除来源后没有卡片的失败项，逐条提示，避免长列表挤占窗口。
                        for ticket in tickets {
                            if let Some(Err(reason)) = results.get(&ticket)
                                && !has_card(catalog, &ticket)
                            {
                                self.install_errors.push_back((ticket, reason.into()));
                            }
                        }
                        None
                    }
                    _ => None,
                };
                if let Some(message) = success {
                    self.completed(message, cx);
                }
            }
            self.run_search(cx);
            if let Some(detail) = &self.detail
                && !self.snapshot.scanning
                && !self.snapshot.plugins.iter().any(|p| p.id == detail.id)
            {
                self.leave_detail(w, cx);
            }
            // 卸载回执可能和插件移除合并。按返回后的页面决定是否需要全局提示。
            if store_finished
                && !matches!(self.page, Page::Plugins | Page::Store)
                && let Some(e) = &self.snapshot.store.error
            {
                self.error = Some(e.as_str().into());
            }
            cx.notify();
        }
        if self.ready && self.leaving.is_none() && self.target.is_some() {
            self.route_target(false, w, cx);
        }
    }

    fn navigation(
        &self,
        compact: bool,
        width: Pixels,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let c = self.colors;
        let item = |button: Button, selected: Option<bool>, height: Pixels| {
            let button = focus_target(button)
                .ghost()
                .when_some(selected, |b, selected| {
                    b.disabled(self.leaving.is_some() || self.installing())
                        .toggled(selected)
                })
                .w_full()
                .h(height)
                .px(if compact { Pixels::ZERO } else { space::MD });
            div()
                .relative()
                .flex_shrink_0()
                .rounded(radius::ITEM)
                .child(button)
                .when(selected == Some(true), |d| {
                    d.bg(tint(c.accent)).child(
                        div()
                            .absolute()
                            .left_0()
                            .top((height - layout::NAV_MARK.height) * 0.5)
                            .h(layout::NAV_MARK.height)
                            .w(layout::NAV_MARK.width)
                            .rounded_full()
                            .bg(c.accent),
                    )
                })
        };
        let mut nav = column()
            .gap(space::XS)
            .w(width)
            .h_full()
            .flex_shrink_0()
            .py(if compact { space::XS } else { space::LG })
            .px(space::SM)
            .bg(c.nav)
            .border_r(stroke::LINE)
            .border_color(c.line);
        // 矮窗省去品牌行，在 QQ 入口上方保留完整的二级菜单项。
        if !compact && w.viewport_size().height >= layout::MIN.height + layout::NAV_ITEM + space::XS
        {
            nav = nav.child(
                row()
                    .flex_shrink_0()
                    .px(space::MD)
                    .h(layout::NAV_ITEM)
                    .mb(space::MD)
                    .child(img(super::environment::app_logo()).size(space::XL))
                    .child(heading("NodeLane")),
            );
        }
        let count = self.snapshot.store.update_count;
        for (page, label, glyph) in Page::ALL {
            if page == Page::Store {
                nav = nav.child(div().py(space::SM).child(divider(c)));
            } else if page == Page::About {
                let qq = super::environment::qq_button(
                    compact,
                    cx.listener(|p, message: &str, _, cx| p.completed(message.into(), cx)),
                );
                nav = nav
                    .child(div().flex_1())
                    .child(item(qq, None, layout::NAV_ITEM));
            }
            let selected = page == self.page && self.detail.is_none();
            let updates = page == Page::Plugins && count > 0;
            let name: SharedString = if updates {
                format!("已安装插件，{count} 个可更新").into()
            } else {
                label.into()
            };
            let content = row()
                .w_full()
                .gap(space::MD)
                .when(compact, |d| d.justify_center())
                .when(compact && updates, |d| d.pr(space::XS).pt(space::XS))
                .child(icon(glyph).text_size(typography::NAV_ICON))
                .when(!compact, |d| {
                    d.child(div().text_size(typography::BODY).flex_1().child(label))
                });
            let button = Button::new(label)
                .accessibility_label(name.clone())
                .when(compact || updates, |b| b.tooltip(name))
                .child(content)
                .on_click(cx.listener(move |p, _, w, cx| p.navigate(page, w, cx)));
            let entry = item(button, Some(selected), layout::NAV_ITEM);
            nav = nav.child(entry.when(updates, |d| {
                // 角标放在按钮裁剪区外；窄窗超过两位数时由提示和读屏给出准确数量。
                let text = if compact && count > 99 {
                    "99+".into()
                } else {
                    count.to_string()
                };
                d.child(
                    caption(c, text)
                        .absolute()
                        .font_weight(typography::EMPHASIS)
                        .text_center()
                        .rounded_full()
                        .bg(c.accent)
                        .text_color(c.on_accent)
                        .when(compact, |b| {
                            b.top(-space::XS)
                                .right(-space::XS)
                                .min_w(typography::NAV_ICON)
                                .px(space::XXS)
                        })
                        .when(!compact, |b| {
                            b.top((layout::NAV_ITEM - typography::BODY_LINE) * 0.5)
                                .right(space::MD)
                                .min_w(typography::BODY_LINE)
                                .line_height(typography::BODY_LINE)
                                .px(space::XS)
                        }),
                )
            }));

            let plugins = &self.snapshot.plugins;
            if page != Page::Plugins || plugins.is_empty() {
                continue;
            }
            let mut list = column().gap(space::XS);
            for plugin in plugins.iter() {
                let id = plugin.id.clone();
                let selected = self.detail.as_ref().is_some_and(|d| d.id == id);
                let content = row()
                    .w_full()
                    .when(compact, |d| d.justify_center())
                    .child(tile_icon(
                        c,
                        &id,
                        plugin.icon.as_ref(),
                        plugin.image.as_deref().and_then(|i| self.images.get(i)),
                        space::XL,
                    ))
                    .when(!compact, |d| {
                        d.child(div().min_w_0().truncate().child(plugin.name.clone()))
                    });
                let key = key(("nav-plugin", &id));
                let focus = w
                    .use_keyed_state(key, cx, |_, cx| cx.focus_handle())
                    .read(cx)
                    .clone();
                let button = Button::new(key)
                    .track_focus(&focus)
                    .accessibility_label(format!("打开 {} 的设置", plugin.name))
                    .tooltip(plugin.name.clone())
                    .child(content)
                    .on_click(cx.listener(move |p, _, w, cx| {
                        p.go_settings(id.clone(), Some(focus.clone()), w, cx);
                    }));
                list = list.child(item(button, Some(selected), control::HEIGHT));
            }
            // 只有二级菜单收缩、滚动，插件再多也能直接访问后面的一级入口。
            let height = (control::HEIGHT + space::XS) * plugins.len() - space::XS;
            nav = nav.child(
                viewport("plugin-nav", &self.plugin_scroll, list)
                    .flex_initial()
                    .h(height)
                    .when(!compact, |d| d.ml(space::XL))
                    .id("plugin-submenu")
                    .role(Role::Group)
                    .aria_label("已安装插件设置"),
            );
        }
        nav
    }

    fn page_content(&mut self, width: Pixels, w: &mut Window, cx: &mut Context<Self>) -> Div {
        if self.leaving.is_some() {
            return self.waiting(cx);
        }
        #[cfg(test)]
        if let Some(sample) = &self.sample {
            if sample.form {
                let snapshot = self.snapshot.clone();
                return column()
                    .gap(space::SECTION)
                    .child(title("表单"))
                    .child(self.settings(&snapshot.plugins[0], w, cx));
            }
            return sample.render(self, cx);
        }
        match self.page {
            Page::Overview => self.overview(width, cx),
            Page::Channels => self.channels(width, cx),
            Page::Plugins if self.detail.is_some() => self.installed_detail(width, w, cx),
            Page::Store | Page::Plugins => self.plugins(width, cx),
            Page::Environment => self.environment(width, w, cx),
            Page::Shortcuts => self.shortcuts_page(cx),
            Page::About => self.about(width, w, cx),
        }
    }

    fn alerts(&self, cx: &Context<Self>) -> Vec<Div> {
        let c = self.colors;
        let mut bars = Vec::new();
        if self.snapshot.hidden {
            bars.push(
                info_bar(c, Severity::Info, "NodeLane Island 已暂停显示").child(self.action(
                    "resume",
                    "恢复显示",
                    Command::Resume,
                    cx,
                )),
            );
        }
        if let Some(reason) = &self.snapshot.config_error {
            bars.push(
                info_bar(c, Severity::Warning, reason.clone()).child(self.action(
                    "edit-config",
                    "修复配置",
                    Command::Open(Open::Config),
                    cx,
                )),
            );
        }
        if let Some(reason) = &self.error {
            bars.push(info_bar(c, Severity::Error, reason.clone()).child(
                icon_button("dismiss", "\u{e711}", "关闭提示").on_click(cx.listener(
                    |p, _, _, cx| {
                        p.error = None;
                        cx.notify();
                    },
                )),
            ));
        }
        if !self.market.open() {
            bars.extend(self.install_error_bar(cx));
        }
        bars
    }
}

impl Render for Panel {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.reduced = self
            .snapshot
            .environment
            .reduced_motion
            .effective(self.system_reduced);
        if cx.reduce_motion() != self.reduced {
            cx.set_reduce_motion(self.reduced);
        }
        let c = self.colors;
        let compact = w.viewport_size().width < layout::COMPACT_AT;
        let (nav_width, pad) = if compact {
            (layout::NAV_RAIL, layout::COMPACT_INSET)
        } else {
            (layout::NAV, layout::PAGE_INSET)
        };
        let width = w.viewport_size().width - nav_width - pad * 2.;
        self.fields.visible.clear();
        self.previews.begin(w);
        self.tracking_channels = false;
        self.store_images.begin(&self.snapshot.store.cache, w, cx);
        let body = column()
            .w_full()
            .p(pad)
            .gap(space::SECTION)
            .children(self.alerts(cx));
        let body = body.child(self.page_content(width, w, cx));
        if !self.tracking_channels {
            self.watch_channels(Vec::new(), cx);
        }
        self.fields.finish(w, cx);
        if let Err(e) = self.previews.finish(&self.service, w) {
            self.error = Some(e.to_string().into());
        }
        // 共用一个播报节点，两条消息各自过期；关闭完成提示不影响撤销。
        let mut notification = match (&self.snapshot.undo, &self.message) {
            (Some((_, label)), Some((text, _))) => Some(format!("{text} · 已删除「{label}」")),
            (Some((_, label)), None) => Some(format!("已删除「{label}」")),
            (None, Some((text, _))) => Some(text.clone()),
            (None, None) => None,
        }
        .map(|text| {
            notice(c, text)
                .when_some(self.snapshot.undo.as_ref(), |bar, (id, _)| {
                    bar.child(
                        self.action(key(("undo", id)), "撤销", Command::Undo(*id), cx)
                            .disabled(self.snapshot.config_error.is_some()),
                    )
                })
                .when(self.message.is_some(), |bar| {
                    bar.child(
                        icon_button("close-notice", "\u{e711}", "关闭完成提示").on_click(
                            cx.listener(|p, _, _, cx| {
                                p.message = None;
                                cx.notify();
                            }),
                        ),
                    )
                })
        });
        let drawer = self.drawer(w, &mut notification, cx);
        let content = column()
            .flex_1()
            .h_full()
            .gap_0()
            .child(viewport("page", &self.scroll, div().child(body)))
            .when_some(notification, |d, bar| {
                d.child(row().justify_center().pb(space::LG).child(bar))
            })
            .children(self.selection_bar(pad, cx));
        let images = self.store_images.clone();
        row()
            .on_children_prepainted(move |_, w, cx| images.finish(w, cx))
            .size_full()
            .gap_0()
            .bg(c.bg)
            .text_color(c.text)
            .font_family(typography::FONTS.ui)
            .map(typography::body)
            .track_focus(&self.focus)
            .capture_action(super::form::copy_selection)
            .on_key_down(cx.listener(|p, e: &KeyDownEvent, w, cx| {
                if e.keystroke.key == "escape" && !e.keystroke.modifiers.modified() {
                    p.back(w, cx);
                } else {
                    p.drawer_key(&e.keystroke, cx);
                }
            }))
            .child(self.navigation(compact, nav_width, w, cx))
            .child(content)
            .children(drawer)
            .child(Self::package_drop(cx))
    }
}
