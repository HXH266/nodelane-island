use super::Window;
use island_core::{
    activity::{ChannelId, ChannelPolicy},
    prefs::{PrefsUpdate, PreviewOutcome, PreviewRequest, PreviewUnavailable, window::Session},
    stage::Input,
};
use island_script::{PendingPreview, PluginRouter, preview_alert};
use std::sync::Arc;

pub(super) struct Preview {
    pub(super) channel: ChannelId,
    generation: u64,
    settings_revision: u64,
    policy: ChannelPolicy,
    pub(super) pending: PendingPreview,
}

// 读取最新路由，防止在试发排队期间停用插件、关闭渠道或改等级后仍打扰桌面。
fn resolve(
    routes: &PluginRouter,
    id: &ChannelId,
    trial: bool,
) -> Result<(u64, u64, ChannelPolicy), PreviewUnavailable> {
    use PreviewUnavailable::*;
    let generation = routes
        .generation(&id.plugin)
        .filter(|g| g.is_active())
        .ok_or(NotRunning)?;
    let spec = routes
        .plugin_spec(&id.plugin)
        .filter(|s| s.policy.enabled)
        .ok_or(NotRunning)?;
    let (base, prefs) = spec
        .policy
        .channel_config(&id.channel)
        .ok_or(NotImplemented)?;
    let policy = prefs.apply(base);
    match policy {
        ChannelPolicy::Alert { enabled: false, .. } if trial => {
            return Err(Failed("此提醒渠道已关闭".into()));
        }
        ChannelPolicy::Activity { .. } if trial => return Err(NotImplemented),
        _ => {}
    }
    Ok((generation.handle, generation.settings_revision(), policy))
}

impl Preview {
    fn start(
        routes: &PluginRouter,
        channel: &ChannelId,
        trial: bool,
    ) -> Result<Self, PreviewUnavailable> {
        let (generation, settings_revision, policy) = resolve(routes, channel, trial)?;
        let name = channel.channel.to_string();
        let request = match policy {
            ChannelPolicy::Alert { level, .. } => PreviewRequest::Alert {
                channel: name,
                level,
            },
            ChannelPolicy::Activity { .. } => PreviewRequest::Activity { channel: name },
        };
        let pending = routes
            .request_preview(&channel.plugin, request)
            .map_err(|_| PreviewUnavailable::Failed("无法请求插件预览".into()))?;
        Ok(Self {
            channel: channel.clone(),
            generation,
            settings_revision,
            policy,
            pending,
        })
    }

    fn take(&mut self, routes: &PluginRouter, trial: bool) -> Option<PreviewOutcome> {
        let reply = self.pending.try_take()?;
        Some(match reply {
            // Lua 错误可能含有凭据草稿，不复制进窗口。
            Err(PreviewUnavailable::Failed(_)) => Err(PreviewUnavailable::Failed(
                "无法获取插件预览，请查看诊断".into(),
            )),
            Err(error) => Err(error),
            Ok(response) => {
                resolve(routes, &self.channel, trial).and_then(|(generation, revision, policy)| {
                    if generation != self.generation {
                        Err(PreviewUnavailable::NotRunning)
                    } else if revision != self.settings_revision || policy != self.policy {
                        Err(PreviewUnavailable::Failed(
                            "设置或渠道策略已更新，请重试".into(),
                        ))
                    } else {
                        Ok(response)
                    }
                })
            }
        })
    }
}

impl Window {
    pub(super) fn select(&mut self, plugin: Option<Arc<str>>, inspecting: bool) {
        self.inspecting = inspecting;
        if self.selected != plugin {
            self.revoke();
            self.selected = plugin;
            self.runtime.routes.notify_diagnostics();
        } else if inspecting && self.state.environment.pump_stats {
            // 同一插件切到诊断时读一次当前计数；统计本身不唤醒偏好窗口。
            self.runtime.routes.notify_diagnostics();
        }
    }

    fn revoke(&mut self) {
        // 只有选中插件才挂载动态页；卡牌不持有会话。
        self.session = None;
        self.state.session = None;
        self.state.actions_pending = false;
        self.generation = None;
    }

    pub(super) fn sync_selection(&mut self) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        let generation = self
            .runtime
            .routes
            .generation(&id)
            .filter(|g| g.is_active())
            .map(|g| g.handle);
        if self.generation != generation {
            self.revoke();
            self.generation = generation;
        }
        // 直达诊断不触发 mount；从设置切来时保留已有会话，继续接收在途编辑回执。
        if !self.inspecting
            && self.state.session.is_none()
            && self
                .runtime
                .routes
                .prefs_capabilities(&id)
                .is_some_and(|c| c.preferences)
        {
            self.sequence += 1;
            let mut session = Session {
                plugin: id.clone(),
                id: self.sequence,
                page: None,
                error: None,
            };
            match self.runtime.routes.open_preferences(&id) {
                Ok(Some(active)) => self.session = Some(active),
                Ok(None) | Err(_) => session.error = Some("无法加载插件偏好页".into()),
            }
            self.state.session = Some(session);
        }
        if let (Some(active), Some(session)) = (&self.session, &mut self.state.session) {
            while let Some(update) = active.try_take() {
                match update {
                    PrefsUpdate::Page(page) => {
                        session.page = Some(page);
                        session.error = None;
                    }
                    PrefsUpdate::NotImplemented => {
                        session.page = None;
                        session.error = Some("插件未提供动态偏好页".into());
                    }
                    PrefsUpdate::Failed(_) | PrefsUpdate::InputFailed(_) => {
                        if matches!(update, PrefsUpdate::InputFailed(_)) {
                            // VM 已撤销邮箱内的后续动作；更新窗口序号，拦住偏好服务中还未投递的保存。
                            self.sequence += 1;
                            session.id = self.sequence;
                        }
                        // 失效回调与重建失败都保留上一有效页。
                        session.error = Some("偏好页操作未完成，请重新确认后重试".into());
                    }
                    PrefsUpdate::Closed => {
                        self.revoke();
                        return;
                    }
                }
            }
            self.state.actions_pending = active.pending_actions();
        }
    }

    pub(super) fn test_alert(&mut self, id: ChannelId) {
        self.state.trial_error = None;
        self.trial = match Preview::start(&self.runtime.routes, &id, true) {
            Ok(job) => Some(job),
            Err(error) => {
                self.state.trial_error = Some((id, error));
                None
            }
        };
    }

    pub(super) fn drain_previews(&mut self) {
        let routes = &self.runtime.routes;
        let results = &mut self.state.previews;
        results.retain(|id, _| self.visible.contains(id));
        self.cards.retain_mut(|job| {
            if !self.visible.contains(&job.channel) {
                return false;
            }
            // 手动复位计时器在取回后仍有信号，必须立即移出等待集合。
            if let Some(reply) = job.take(routes, false) {
                results.insert(job.channel.clone(), reply.map(Arc::new));
                return false;
            }
            true
        });
        // 同时只请求两排卡，避免快速滚动填满插件信箱或系统等待集合。
        for id in &self.visible {
            if self.cards.len() == 4 {
                break;
            }
            if results.contains_key(id)
                || self.cards.iter().any(|p| &p.channel == id)
                || !self
                    .state
                    .plugins
                    .iter()
                    .any(|p| p.id == id.plugin && p.preview)
            {
                continue;
            }
            match Preview::start(routes, id, false) {
                Ok(job) => self.cards.push(job),
                Err(error) => {
                    results.insert(id.clone(), Err(error));
                }
            }
        }
        // 仅显式试发拥有发布到桌面的路径。
        if let Some(reply) = self.trial.as_mut().and_then(|job| job.take(routes, true)) {
            let job = self.trial.take().expect("已取到试发结果");
            if !self.state.plugins.iter().any(|p| {
                p.id == job.channel.plugin && p.generation == Some(job.generation) && p.preview
            }) {
                return;
            }
            let channel = job.channel;
            let sent = reply.and_then(|response| {
                // 紧凑菜单也可能在预览途中关闭渠道。仅显式试发在后台核对未落盘事务。
                let current = self.runtime.writers.config.overrides().is_ok_and(|file| {
                    routes
                        .plugin_spec(&channel.plugin)
                        .is_some_and(|spec| spec.allows_trial(&channel.channel, job.policy, &file))
                        && routes.generation(&channel.plugin).is_some_and(|g| {
                            g.is_active()
                                && g.handle == job.generation
                                && g.settings_revision() == job.settings_revision
                        })
                });
                if !current {
                    return Err(PreviewUnavailable::Failed("渠道策略已更改，请重试".into()));
                }
                let command = preview_alert(&channel.plugin, &channel.channel, response);
                self.controls.ui.send(Input::Command(command)).map_err(|_| {
                    PreviewUnavailable::Failed("NodeLane Island 已停止接收试发".into())
                })
            });
            if let Err(error) = sent {
                self.state.trial_error = Some((channel, error));
            }
        }
    }
}
