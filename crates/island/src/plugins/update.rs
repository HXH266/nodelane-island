//! 宿主升级独立于插件源。启动只检查，下载和安装分别由用户确认，关偏好不影响下载。
#[cfg(test)]
mod tests;

use anyhow::{Context, Result, ensure};
use island::upgrade::{
    Kind, MAX_INDEX, PUBLIC_KEY, attempt, folder, host_dir, publish, registered, verified_file,
    verify, zip,
};
use island_core::{
    activity::{ExpandedSize, ExpandedViews, HostCommand},
    prefs::window::{AppUpdate, Installer, UpdateStage},
    stage::Input,
    view::{Align, Color, Size, Stack, TextStyle, View, ViewKind, Width},
};
use island_http::Network;
use island_script::package;
use island_win::{InputSender, launch_and_wait_ready, named_objects::Event};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
    thread,
    time::{Duration, Instant},
};

const INDEX: &str = "https://island.nodelane.net/updates/latest.json";
// 插件 ID 不含 NUL，宿主按钮不会与任何诊断目标重名。
pub(super) const ACTION: &str = "\0island/update/";
pub(super) const PLUGIN_ACTION: &str = "\0island/plugin-updates";

fn update_button(text: &str, action: &str) -> View {
    let arrow = View::symbol_with("ChevronRight", Some(12.), None);
    let label = View::hstack(6., vec![View::text(text, TextStyle::Metric), arrow]);
    let mut button = View::accent_button(label, Color::rgb(0x1569E0)).key(action);
    button.common.frame.width = Width::Fill;
    button.common.frame.min.width = 92.;
    button
}

fn update_actions(action: &str) -> View {
    // 普通按钮只结束 Alert；主按钮按动作 Key 打开对应的更新页。
    let later = View::button(View::text("暂不更新", TextStyle::Label)).frame(Some(112.), None);
    View::hstack(10., vec![later, update_button("查看更新", action)])
}

pub(super) fn plugin_announcement(count: usize) -> HostCommand {
    island_script::host_alert(
        PLUGIN_ACTION,
        ExpandedViews {
            leading: Some(View::symbol_with(
                "\u{eca5}",
                Some(32.),
                Some(Color::ACCENT_DEFAULT),
            )),
            center: Some(View::text(
                &format!("{count} 个插件可更新"),
                TextStyle::Title,
            )),
            bottom: Some(update_actions(PLUGIN_ACTION)),
            ..Default::default()
        },
    )
}

fn ready_alert(setup: &Installer) -> HostCommand {
    let message = format!("v{} 已下载并验证", setup.version);
    island_script::host_alert(
        &format!("{ACTION}{}", setup.version),
        ExpandedViews {
            center: Some(View::text(&message, TextStyle::Title)),
            bottom: Some(update_button("选择更新时间", ACTION)),
            ..Default::default()
        },
    )
}

fn announcement(setup: &Installer, notes: &str) -> HostCommand {
    use TextStyle::{Metric, Subtitle, Title};
    let column = |spacing, children| {
        View::new(ViewKind::VStack(Stack {
            spacing,
            align: Align::Start,
            children,
        }))
    };
    let version = format!("v{}  →  v{}", env!("CARGO_PKG_VERSION"), setup.version);
    let size = format!("{:.1} MiB", setup.size as f64 / 1048576.);
    // 岛上只展示两行摘要，保留原始换行和完整说明供「关于」查看。
    let summary = notes.split_whitespace().collect::<Vec<_>>().join(" ");
    let summary = if summary.is_empty() {
        "请前往「关于」下载更新，下载完成后可选择安装时间。"
    } else {
        &summary
    };
    let mut body = View::text_with(summary, Subtitle, Some(Color::rgb(0xD6D6DE)), None);
    if let ViewKind::Text(text) = &mut body.kind {
        text.lines = 2;
    }
    let logo = island_script::decode_image(
        include_bytes!("../../update.png"),
        Some(Size::new(56., 56.)),
    )
    .map(|image| View::image(image, None, Some(0.)))
    .unwrap_or_else(|_| View::symbol("Sync"));
    let actions = update_actions(ACTION);
    let title = View::text("NodeLane Island 更新", Title);
    let version = View::text_with(&version, Subtitle, Some(Color::rgb(0x77BDFF)), None);
    let download = View::symbol_with("Download", Some(14.), Some(Color::ACCENT_DEFAULT));
    let expanded = ExpandedViews {
        size: ExpandedSize::L,
        leading: Some(logo),
        center: Some(column(2., vec![title, version])),
        trailing: Some(View::hstack(6., vec![download, View::text(&size, Metric)])),
        bottom: Some(column(0., vec![body, View::spacer(0.), actions])),
        ..Default::default()
    };
    island_script::host_alert(&format!("{ACTION}{}", setup.version), expanded)
}

fn newer_than_record(bytes: &[u8], version: &str) -> Result<bool> {
    let next = package::version(version)?;
    let last = str::from_utf8(bytes)
        .ok()
        .and_then(|s| package::version(s).ok());
    Ok(last.is_none_or(|v| v < next))
}

fn should_notify(dir: &Path, version: &str) -> Result<bool> {
    let last = crate::config_writer::read_file(&dir.join("notified"))?;
    newer_than_record(last.as_deref().unwrap_or_default(), version)
}

pub(super) fn mark_notified(dir: &Path, version: &str) -> Result<bool> {
    // 只记最高已提醒版本，清单回退也不重复打扰。
    crate::config_writer::update_file(&dir.join("notified"), |bytes| {
        Ok(newer_than_record(bytes, version)?.then(|| version.to_owned()))
    })
}

fn save(kind: Kind, dir: &Path, installer: &Installer, bytes: &[u8]) -> Result<()> {
    verify(installer, bytes)?;
    publish(&dir.join(kind.filename(&installer.version)), bytes, true)
}

fn location() -> Result<(PathBuf, bool)> {
    let exe = std::env::current_exe()?;
    let dir = host_dir(&exe)?;
    Ok((dir.to_owned(), registered(dir)?))
}

// 首启引导仍只适用于当前用户登记的安装版。
pub(super) fn installation() -> Option<PathBuf> {
    let (dir, installed) = location().ok()?;
    installed.then_some(dir)
}

pub(super) struct Pending {
    installer: Installer,
    // 签名原文留在宿主，退出时也不重新请求可能已指向其它版本的线上清单。
    zip_index: Option<Arc<[u8]>>,
}

pub(super) fn launch(pending: &Pending, restart: bool) -> Result<()> {
    let (dir, installed) = location()?;
    let installer = &pending.installer;
    if let Some(index) = &pending.zip_index {
        return zip::launch(&dir, restart, Some((installer, index)));
    }
    // 退出时安装可能距下载已有数小时，两种入口都必须重新锁定并验证。
    ensure!(installed, "找不到 NodeLane Island 的安装位置");
    let (updates, _locks) = folder(false)?;
    let path = updates.join(Kind::Setup.filename(&installer.version));
    let (_file, _) = verified_file(&path, installer).context("更新文件已改变，请重试")?;
    let (id, ready) = attempt()?;
    let args = format!(
        r#"/SILENT /NORESTART /NOCLOSEAPPLICATIONS /ISLANDUPDATE={id} /ISLANDRESTART={} /DIR="{}""#,
        u8::from(restart),
        dir.to_str().context("无法识别安装路径")?
    );
    Ok(launch_and_wait_ready(&path, &args, &ready)?)
}

type Job = Box<dyn FnOnce(&Service) -> Result<()> + Send>;

#[derive(Default)]
struct State {
    update: AppUpdate,
    // 下载直链只留在宿主，偏好进程仍只回传已展示的发行信息。
    download_url: Option<String>,
    zip_index: Option<Arc<[u8]>>,
    epoch: u64,
    workers: u8,
    queued: Option<Job>,
}

impl State {
    fn stage(&mut self, installer: &Installer) -> Result<&mut UpdateStage> {
        if let AppUpdate::Available(shown, _, stage) = &mut self.update
            && shown == installer
        {
            return Ok(stage);
        }
        anyhow::bail!("版本已变化，请重新检查更新")
    }

    fn begin_download(&mut self, installer: &Installer) -> Result<u64> {
        let id = self.epoch + 1;
        let stage = self.stage(installer)?;
        ensure!(*stage == UpdateStage::Offered, "下载状态已变化");
        *stage = UpdateStage::Downloading {
            id,
            received: 0,
            bytes_per_second: 0,
        };
        self.epoch = id;
        Ok(id)
    }

    fn downloading(&mut self, id: u64) -> Option<&mut UpdateStage> {
        if let AppUpdate::Available(_, _, stage) = &mut self.update
            && matches!(stage, UpdateStage::Downloading { id: current, .. } if *current == id)
        {
            return Some(stage);
        }
        None
    }

    fn ready(&mut self, installer: &Installer) -> Result<&mut UpdateStage> {
        let stage = self.stage(installer)?;
        ensure!(
            matches!(stage, UpdateStage::Ready | UpdateStage::OnExit),
            "更新尚未下载完成"
        );
        Ok(stage)
    }
}

pub(super) struct Service {
    kind: Kind,
    state: Mutex<State>,
    // 下载进度单独唤醒偏好，避免每个采样点都重建插件诊断和同步商店。
    pub changed: Event,
}

impl Service {
    pub fn new() -> Result<Arc<Self>> {
        let (kind, update) = match location() {
            Ok((_, true)) => (Kind::Setup, AppUpdate::Idle),
            Ok((dir, false)) if zip::is_distribution(&dir) => (Kind::Zip, AppUpdate::Idle),
            _ => (Kind::Setup, AppUpdate::Disabled),
        };
        Ok(Arc::new(Self {
            kind,
            state: Mutex::new(State {
                update,
                ..Default::default()
            }),
            changed: Event::auto_reset(None)?,
        }))
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().expect("app update")
    }

    pub fn snapshot(&self) -> AppUpdate {
        self.lock().update.clone()
    }

    pub fn check(self: &Arc<Self>, startup: Option<InputSender>) {
        let mut state = self.lock();
        if matches!(state.update, AppUpdate::Disabled | AppUpdate::Available(..))
            || state.update.busy()
        {
            return;
        }
        state.update = AppUpdate::Checking;
        self.start(&mut state, move |service| {
            let data = Network::System
                .bytes(INDEX, MAX_INDEX)
                .context("无法获取更新清单")?;
            let kind = service.kind;
            let (mut update, download_url) =
                kind.parse(&data, env!("CARGO_PKG_VERSION"), PUBLIC_KEY)?;
            if let AppUpdate::Available(setup, notes, stage) = &mut update
                && let Ok((dir, _locks)) = folder(false)
            {
                // 未选择安装或系统提示取消后可复用已验证的包，不沿用上次的安装决定。
                if verified_file(&dir.join(kind.filename(&setup.version)), setup).is_ok() {
                    *stage = UpdateStage::Ready;
                }
                // 全屏、暂停或排队过期都不算看过；首帧回执交给宿主后台写入。
                if let Some(ui) = startup
                    && should_notify(&dir, &setup.version).unwrap_or(false)
                {
                    let alert = if *stage == UpdateStage::Ready {
                        ready_alert(setup)
                    } else {
                        announcement(setup, notes)
                    };
                    ui.send(Input::Command(alert))?;
                }
            }
            let mut state = service.lock();
            state.download_url = download_url;
            state.zip_index = (kind == Kind::Zip).then(|| data.into());
            state.update = update;
            Ok(())
        });
    }

    pub fn download(self: &Arc<Self>, installer: Installer, ui: InputSender) -> Result<()> {
        let mut state = self.lock();
        let id = state.begin_download(&installer)?;
        self.start(&mut state, move |service| {
            service.receive(id, &installer).context("无法下载更新")?;
            // 关窗后仍能从岛上直达「关于」。提醒被压制不影响已下载状态。
            let _ = ui.send(Input::Command(ready_alert(&installer)));
            Ok(())
        });
        Ok(())
    }

    fn receive(&self, id: u64, installer: &Installer) -> Result<()> {
        let mut sample = Instant::now();
        let mut previous = 0;
        let url = self.lock().download_url.clone().context("缺少更新包地址")?;
        let bytes =
            Network::System
                .prepare(&url, installer.size)?
                .download(|received| -> Result<()> {
                    let mut state = self.lock();
                    let stage = state.downloading(id).context("下载已取消")?;
                    // libcurl 空闲时也会检查取消，只有数据增加时才更新界面。
                    let elapsed = sample.elapsed();
                    if received > previous && elapsed >= Duration::from_millis(250) {
                        *stage = UpdateStage::Downloading {
                            id,
                            received,
                            bytes_per_second: ((received - previous) as f64 / elapsed.as_secs_f64())
                                as u64,
                        };
                        drop(state);
                        previous = received;
                        sample = Instant::now();
                        self.changed.signal()?;
                    }
                    Ok(())
                })?;
        self.finish_download(id, installer, &bytes)
    }

    fn finish_download(&self, id: u64, installer: &Installer, bytes: &[u8]) -> Result<()> {
        // 和取消共用同一把锁；只有先到达文件末尾的本次下载才能发布安装包。
        *self.lock().downloading(id).context("下载已取消")? = UpdateStage::Verifying;
        self.changed.signal()?;
        save(self.kind, &folder(true)?.0, installer, bytes)?;
        *self.lock().stage(installer)? = UpdateStage::Ready;
        Ok(())
    }

    pub fn cancel(&self, id: u64) {
        let mut state = self.lock();
        if let Some(stage) = state.downloading(id) {
            *stage = UpdateStage::Offered;
            // 立即允许重试，仍在同步网络调用中的旧任务不能覆盖新状态。
            state.epoch += 1;
            state.queued = None;
        }
    }

    pub fn schedule(&self, installer: &Installer, enabled: bool) -> Result<()> {
        *self.lock().ready(installer)? = if enabled {
            UpdateStage::OnExit
        } else {
            UpdateStage::Ready
        };
        Ok(())
    }

    pub fn deferred(&self) -> Option<Pending> {
        let state = self.lock();
        match &state.update {
            AppUpdate::Available(installer, _, UpdateStage::OnExit) => Some(Pending {
                installer: installer.clone(),
                zip_index: state.zip_index.clone(),
            }),
            _ => None,
        }
    }

    pub fn install(
        self: &Arc<Self>,
        installer: Installer,
        ui: InputSender,
        drained: super::store::Drain,
    ) -> Result<()> {
        let mut state = self.lock();
        state.ready(&installer)?;
        let pending = Pending {
            installer,
            zip_index: state.zip_index.clone(),
        };
        state.update = AppUpdate::Installing;
        self.start(&mut state, move |_| {
            // 交接后宿主退出时间有限，只有确认立即重启后才排空商店。
            drained.ready.recv().context("插件商店已停止")?;
            launch(&pending, true)?;
            ui.quit()?;
            drained.commit();
            Ok(())
        });
        Ok(())
    }

    fn start(
        self: &Arc<Self>,
        state: &mut State,
        work: impl FnOnce(&Self) -> Result<()> + Send + 'static,
    ) {
        // 允许一次立即重试。若两次取消都卡在同步读取，只保留最新请求，
        // 复用先返回的线程，避免慢网下反复取消堆积线程、连接与安装包缓存。
        let mut job: Job = Box::new(work);
        if state.workers == 2 {
            state.queued = Some(job);
            return;
        }
        state.workers += 1;
        let service = self.clone();
        let mut epoch = state.epoch;
        if let Err(error) = thread::Builder::new()
            .name("Island update".into())
            .spawn(move || {
                loop {
                    let current = service.lock().epoch == epoch;
                    let result = if current { job(&service) } else { Ok(()) };
                    let mut state = service.lock();
                    if state.epoch == epoch {
                        if let Err(error) = result {
                            state.update = AppUpdate::Failed(format!("{error:#}"));
                        }
                        let _ = service.changed.signal();
                    }
                    let Some(next) = state.queued.take() else {
                        state.workers -= 1;
                        return;
                    };
                    job = next;
                    epoch = state.epoch;
                }
            })
        {
            state.workers -= 1;
            state.update = AppUpdate::Failed(format!("无法启动更新任务：{error}"));
        }
    }
}
