use super::{Command, Down, Error, Inbox, Signals, Snapshot, State, Up, preview::Tile};
use gpui::{RenderImage, Window};
use island_core::{prefs::PrefsNode as Node, view::DecodedImage};
use std::{
    collections::HashMap,
    io,
    sync::{Arc, Mutex, Weak},
    thread::{self, JoinHandle},
};
use windows::Win32::{
    Foundation::WAIT_FAILED,
    System::Threading::{INFINITE, WaitForSingleObject},
};

type Pending = Arc<Mutex<Option<Box<(u64, Snapshot)>>>>;
pub(super) enum Source {
    Host(Pending),
    #[cfg(test)]
    Fixture(Box<dyn super::Backend>),
}

fn preserve_errors(next: &mut Snapshot, unread: &Snapshot) {
    // 合并未读快照时保留失败回执；紧跟错误的重建不能让窗口误判操作成功。
    if next.error.is_none() {
        next.error.clone_from(&unread.error);
    }
    if let (Some(new), Some(old)) = (&mut next.session, &unread.session)
        && new.id == old.id
        && new.error.is_none()
    {
        new.error.clone_from(&old.error);
    }
}

pub(super) fn connect(
    shared: Arc<Mutex<State>>,
    wakes: Arc<Signals>,
) -> Result<(Source, JoinHandle<()>), Error> {
    let latest = Pending::default();
    let source = Source::Host(latest.clone());
    let reader = thread::Builder::new()
        .name("Island snapshot input".into())
        .spawn(move || {
            let mut inbox = Inbox::default();
            let mut pipe = io::stdin().lock();
            loop {
                match inbox.down(&mut pipe) {
                    Ok(Down::Data(mut data)) => {
                        let mut slot = latest.lock().expect("pending snapshot");
                        if let Some(old) = &*slot {
                            preserve_errors(&mut data.1, &old.1);
                        }
                        *slot = Some(data);
                        drop(slot);
                        let _ = wakes.service.signal();
                    }
                    Ok(Down::Activate(id, target)) => {
                        let mut state = shared.lock().expect("preferences lifecycle");
                        state.request = Some(target);
                        state.activation = id;
                        wakes.notify();
                    }
                    Ok(Down::Stop) => {
                        shared.lock().expect("preferences lifecycle").stopped = true;
                        wakes.notify();
                    }
                    Ok(Down::Bye) => return,
                    // 宿主异常退出时管道断开；即使模态文件选择器仍打开也不遗留进程。
                    _ => std::process::exit(1),
                }
            }
        })?;
    Ok((source, reader))
}

#[derive(Default)]
pub(super) struct Images(HashMap<(u64, u32, u32), Arc<RenderImage>>);

fn visit_media(nodes: &[Node], add: &mut impl FnMut(&DecodedImage)) {
    for node in nodes {
        match node.content() {
            Node::Image(item) | Node::Avatar(item) | Node::QrCode(item) => add(&item.source),
            Node::Stack { children, .. }
            | Node::Grid { children, .. }
            | Node::Card { children, .. }
            | Node::Tree { children, .. }
            | Node::Section { children, .. } => visit_media(children, add),
            Node::Row {
                trailing: Some(child),
                ..
            } => visit_media(std::slice::from_ref(child.as_ref()), add),
            _ => {}
        }
    }
}

impl Images {
    pub fn get(&self, image: &DecodedImage) -> Option<&Arc<RenderImage>> {
        self.0.get(&(image.source_hash, image.width, image.height))
    }

    pub fn replace(&mut self, next: Self, window: &mut Window) {
        for (key, image) in std::mem::replace(self, next).0 {
            if !self.0.get(&key).is_some_and(|new| Arc::ptr_eq(new, &image)) {
                let _ = window.drop_image(image);
            }
        }
    }

    // 插件运行时的预乘 BGRA 在服务线程转为可绘制帧。
    fn prepare(&self, snapshot: &Snapshot) -> Self {
        let mut next = Self::default();
        let mut add = |image: &DecodedImage| {
            let key = (image.source_hash, image.width, image.height);
            if let std::collections::hash_map::Entry::Vacant(slot) = next.0.entry(key)
                && let Some(frame) = self
                    .get(image)
                    .cloned()
                    .or_else(|| super::render_image(image.width, image.height, image.bgra.to_vec()))
            {
                slot.insert(frame);
            }
        };
        for image in snapshot.plugins.iter().filter_map(|p| p.image.as_ref()) {
            add(image);
        }
        if let Some(page) = snapshot.session.as_ref().and_then(|s| s.page.as_deref()) {
            // 窗口切换标签不重新请求快照；草稿打开时只有子视图可见。
            if let Some(draft) = &page.subview {
                visit_media(&draft.children, &mut add);
            } else {
                for tab in &page.tabs {
                    visit_media(&tab.children, &mut add);
                }
            }
        }
        next
    }
}

#[derive(Default)]
struct Exchange {
    commands: Vec<Command>,
    sent: u64,
    confirmed: u64,
    last_action: u64,
    activated: Option<u64>,
    raster: Option<Vec<Weak<Tile>>>,
    raster_ready: bool,
    latest: Option<(u64, Snapshot, Images)>,
    closed: bool,
}

pub(super) struct Service {
    data: Arc<Mutex<Exchange>>,
    wakes: Arc<Signals>,
    worker: Option<JoinHandle<()>>,
}

impl Service {
    pub fn start(source: Source, wakes: Arc<Signals>) -> Result<Self, Error> {
        let data = Arc::<Mutex<Exchange>>::default();
        let shared = data.clone();
        let signals = wakes.clone();
        let worker = thread::Builder::new()
            .name("Island preferences service".into())
            .spawn(move || {
                if let Err(error) = serve(source, &shared, &signals) {
                    let mut slot = shared.lock().expect("preferences exchange");
                    slot.closed = true;
                    slot.commands.clear();
                    let message = format!("偏好服务已停止：{error}");
                    let mut snapshot = Snapshot {
                        error: Some(message.clone().into()),
                        ..Default::default()
                    };
                    // 宿主确认转交不等于商店已完成，断管不能伪造成功的空闲快照。
                    Arc::make_mut(&mut snapshot.store).error = Some(message);
                    slot.latest = Some((slot.confirmed, snapshot, Images::default()));
                    drop(slot);
                    signals.notify();
                }
            })?;
        Ok(Self {
            data,
            wakes,
            worker: Some(worker),
        })
    }

    pub fn activated(&self, id: u64) {
        self.data.lock().expect("preferences exchange").activated = Some(id);
        let _ = self.wakes.service.signal();
    }

    pub fn take(&self) -> Option<(u64, Snapshot, Images)> {
        self.data
            .lock()
            .expect("preferences exchange")
            .latest
            .take()
    }

    pub fn rasterize(&self, missing: Vec<Weak<Tile>>) -> Result<(), Error> {
        // 仅保留当前排版的缺图集合；离开页面后空集合通知后台释放预览设备。
        self.data.lock().expect("preferences exchange").raster = Some(missing);
        self.wakes.service.signal()
    }

    pub fn raster_ready(&self) -> bool {
        std::mem::take(&mut self.data.lock().expect("preferences exchange").raster_ready)
    }

    pub fn action_after(&self, through: u64) -> bool {
        let slot = self.data.lock().expect("preferences exchange");
        !slot.closed && slot.last_action > through
    }

    pub fn unconfirmed(&self, through: u64) -> bool {
        let slot = self.data.lock().expect("preferences exchange");
        !slot.closed && slot.sent > through
    }

    pub fn send(&self, command: Command) -> Result<u64, Error> {
        let mut queue = self.data.lock().expect("preferences exchange");
        if queue.closed {
            return Err(Error::Check("偏好服务已停止，请重新打开窗口"));
        }
        // 连续滚动只保留最终视口；切页和离散操作是不可跨越的提交边界。
        if matches!(
            (queue.commands.last(), &command),
            (
                Some(Command::VisibleChannels(_)),
                Command::VisibleChannels(_)
            )
        ) {
            queue.commands.pop();
        } else if let (
            Some(Command::Setting {
                plugin: a, key: k, ..
            }),
            Command::Setting {
                plugin: b, key: l, ..
            },
        ) = (queue.commands.last(), &command)
            && a == b
            && k == l
        {
            queue.commands.pop();
        }
        if queue.commands.len() == 64 {
            return Err(Error::Check("偏好服务繁忙，操作未提交，请重试"));
        }
        queue.sent += 1;
        let serial = queue.sent;
        if matches!(command, Command::Action { .. }) {
            queue.last_action = serial;
        }
        queue.commands.push(command);
        drop(queue);
        self.wakes.service.signal()?;
        Ok(serial)
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        self.data.lock().expect("preferences exchange").closed = true;
        let _ = self.wakes.service.signal();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn serve(mut source: Source, data: &Mutex<Exchange>, wakes: &Signals) -> Result<(), Error> {
    let _apartment = crate::native::Apartment::init()?;
    let mut renderer = None;
    let mut images = Images::default();
    let mut pending = 0;
    loop {
        let mut update = match &source {
            Source::Host(latest) => latest.lock().expect("pending snapshot").take().map(|v| *v),
            #[cfg(test)]
            Source::Fixture(_) => None,
        };
        // 仅一批在途，等待回执期间继续合并视口和同字段编辑。关窗时最后一批紧跟前一批。
        let (commands, through, raster, activated, closed) = {
            let mut slot = data.lock().expect("preferences exchange");
            if let Some((serial, _)) = &update {
                slot.confirmed = *serial;
            }
            (
                if pending == slot.confirmed || slot.closed {
                    std::mem::take(&mut slot.commands)
                } else {
                    Vec::new()
                },
                slot.sent,
                slot.raster.take(),
                slot.activated.take(),
                slot.closed,
            )
        };
        if let Some(id) = activated {
            Up::Activated(id).send()?;
        }
        match &mut source {
            Source::Host(_) => {
                if !commands.is_empty() {
                    Up::Batch(through, commands).send()?;
                    pending = through;
                }
            }
            #[cfg(test)]
            Source::Fixture(backend) => {
                for command in commands {
                    backend.command(command).unwrap();
                }
                update = Some((through, backend.snapshot()));
            }
        }
        // 关窗前的最后一次失焦仍须提交，服务析构随后释放选择及订阅。
        if closed {
            break;
        }
        if let Some(jobs) = raster {
            if jobs.is_empty() {
                renderer = None;
            }
            for job in jobs {
                if let Some(tile) = job.upgrade() {
                    tile.draw(&mut renderer);
                }
            }
            data.lock().expect("preferences exchange").raster_ready = true;
            wakes.notify();
        }
        if let Some((serial, mut snapshot)) = update.take() {
            images = images.prepare(&snapshot);
            let next_images = Images(images.0.clone());
            let mut slot = data.lock().expect("preferences exchange");
            if let Some((_, unread, _)) = &slot.latest {
                preserve_errors(&mut snapshot, unread);
            }
            let previous = slot.latest.replace((serial, snapshot, next_images));
            drop(slot);
            drop(previous);
            wakes.notify();
        }
        // SAFETY: UI 和管道读取线程共享此事件，Service 退出后才释放。
        if unsafe { WaitForSingleObject(wakes.service.handle(), INFINITE) } == WAIT_FAILED {
            return Err(windows::core::Error::from_thread().into());
        }
    }
    Ok(())
}
