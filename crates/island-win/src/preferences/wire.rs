//! 私有管道协议。只在后台线程编解码，字段穷举在 schema 中，核心模型不依赖传输库。
use super::{Down, Up};
use std::{
    any::{Any, TypeId},
    collections::{BTreeMap, BTreeSet, HashMap},
    ffi::OsString,
    io::{self, Read, Write},
    num::NonZeroU16,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::PathBuf,
    rc::Rc,
    sync::Arc,
    time::Duration,
};

// 一次仅允许一个请求在途。快照包含已解码图片，命令只有表单值和标识。
const MAX_SNAPSHOT: usize = 128 << 20;
const MAX_COMMAND: usize = 8 << 20;
const INVALID: io::ErrorKind = io::ErrorKind::InvalidData;

trait Wire: Sized {
    fn put(&self, out: &mut Output);
    fn get(input: &mut Input<'_>) -> Option<Self>;
}

// 仅引用上一份快照或本帧已发送的对象。弱引用防止地址复用，管道中只出现序号；
// 即使文本相同，新错误/页面也必须保留独立身份，避免重放提示或误投迟到的编辑。
type Key = (TypeId, usize);
// 先序排列，长度包括本节点。复用外层（如 Catalog）时连同其内部图片一起带到下一帧，
// 否则外层随后重建会重发全部像素。索引和子树长度由两端独立生成。
#[derive(Clone)]
struct Entry {
    value: Rc<dyn Any>,
    span: usize,
}

#[derive(Default)]
struct Sent {
    ids: HashMap<Key, usize>,
    entries: Vec<(Key, Entry)>,
}
type Received = Vec<Entry>;
const CURRENT: u32 = 1 << 31;

#[derive(Default)]
pub(super) struct Output {
    data: Vec<u8>,
    overflow: bool,
    previous: Sent,
    next: Sent,
    preview_bytes: usize,
    sample_time: Duration,
}

impl Output {
    fn encode(&mut self, value: &impl Wire) {
        self.data.clear();
        self.overflow = false;
        self.preview_bytes = 0;
        // 整份预览共用一个时刻，图片编码耗时不会让同一时钟的多个读数错开。
        self.sample_time = island_core::clock::epoch().elapsed();
        self.next.ids.clear();
        self.next.entries.clear();
        value.put(self);
    }

    fn send(
        &mut self,
        pipe: &mut impl Write,
        value: &impl Wire,
        limit: usize,
        keep: bool,
    ) -> io::Result<()> {
        self.encode(value);
        self.write(pipe, limit, keep)
    }

    fn write(&mut self, pipe: &mut impl Write, limit: usize, keep: bool) -> io::Result<()> {
        if self.overflow || self.data.len() > limit {
            return Err(INVALID.into());
        }
        pipe.write_all(&(self.data.len() as u32).to_le_bytes())?;
        pipe.write_all(&self.data)?;
        pipe.flush()?;
        // 浏览过大图后不让管道缓冲在宿主中一直保留到关窗。
        if self.data.capacity() > 1 << 20 {
            self.data = Vec::new();
        }
        if keep {
            std::mem::swap(&mut self.previous, &mut self.next);
            self.next.entries.clear();
        }
        Ok(())
    }

    pub(super) fn down(&mut self, pipe: &mut impl Write, value: &Down) -> io::Result<()> {
        self.down_limited(pipe, value, MAX_SNAPSHOT)
    }

    fn down_limited(
        &mut self,
        pipe: &mut impl Write,
        value: &Down,
        limit: usize,
    ) -> io::Result<()> {
        self.encode(value);
        // 写入管道前才允许回退。重编整帧以丢弃未发送的对象索引，保留回执和其他设置。
        if (self.overflow || self.data.len() > limit)
            && let Down::Data(data) = value
            && data.1.session.as_ref().is_some_and(|s| s.page.is_some())
        {
            let mut data = data.clone();
            let session = data.1.session.as_mut().expect("快照包含插件页面");
            session.page = None;
            session.error = Some("插件设置页过大，请减少单页内容或图片。".into());
            self.encode(&Down::Data(data));
        }
        self.write(pipe, limit, matches!(value, Down::Data(_)))
    }

    fn shared<T: ?Sized + 'static>(&mut self, value: &Arc<T>, write: impl FnOnce(&mut Self)) {
        let key = (TypeId::of::<T>(), Arc::as_ptr(value).cast::<()>() as usize);
        if let Some(&index) = self.next.ids.get(&key) {
            (CURRENT | (index as u32 + 1)).put(self);
            return;
        }
        let index = self.next.entries.len();
        if let Some(&old) = self.previous.ids.get(&key) {
            (old as u32 + 1).put(self);
            let span = self.previous.entries[old].1.span;
            for (key, entry) in &self.previous.entries[old..old + span] {
                self.next.ids.entry(*key).or_insert(self.next.entries.len());
                self.next.entries.push((*key, entry.clone()));
            }
            return;
        }
        0u32.put(self);
        self.next.ids.insert(key, index);
        self.next.entries.push((
            key,
            Entry {
                value: Rc::new(Arc::downgrade(value)),
                span: 0,
            },
        ));
        write(self);
        self.next.entries[index].1.span = self.next.entries.len() - index;
    }
}

impl Up {
    pub fn send(&self) -> io::Result<()> {
        Output::default().send(&mut io::stdout().lock(), self, MAX_COMMAND, false)
    }

    pub(super) fn read(pipe: &mut impl Read) -> io::Result<Self> {
        read(pipe, MAX_COMMAND, &[], &mut Vec::new())
    }
}

#[derive(Default)]
pub struct Inbox(Received);

impl Inbox {
    pub fn down(&mut self, pipe: &mut impl Read) -> io::Result<Down> {
        let mut next = Vec::new();
        let message = read(pipe, MAX_SNAPSHOT, &self.0, &mut next)?;
        if matches!(message, Down::Data(_)) {
            self.0 = next;
        }
        Ok(message)
    }
}

struct Input<'a> {
    data: &'a [u8],
    previous: &'a [Entry],
    next: &'a mut Received,
    depth: u8,
    budget: usize,
}

fn read<T: Wire>(
    pipe: &mut impl Read,
    limit: usize,
    previous: &[Entry],
    next: &mut Received,
) -> io::Result<T> {
    let mut size = [0; 4];
    pipe.read_exact(&mut size)?;
    let size = u32::from_le_bytes(size) as usize;
    if size > limit {
        return Err(INVALID.into());
    }
    let mut data = vec![0; size];
    pipe.read_exact(&mut data)?;
    let mut input = Input {
        data: &data,
        previous,
        next,
        depth: 96,
        budget: limit * 2,
    };
    T::get(&mut input)
        .filter(|_| input.data.is_empty())
        .ok_or_else(|| INVALID.into())
}

impl<'a> Input<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        self.data.split_off(..n)
    }

    fn count<T>(&mut self) -> Option<usize> {
        let n = u32::get(self)? as usize;
        self.budget = self
            .budget
            .checked_sub(n.checked_mul(size_of::<T>().max(1))?)?;
        (n <= self.data.len()).then_some(n)
    }

    fn shared<T: ?Sized + 'static>(
        &mut self,
        read: impl FnOnce(&mut Self) -> Option<Arc<T>>,
    ) -> Option<Arc<T>> {
        let id = u32::get(self)?;
        if id & CURRENT != 0 {
            return self
                .next
                .get((id ^ CURRENT).checked_sub(1)? as usize)?
                .value
                .downcast_ref::<Arc<T>>()
                .cloned();
        }
        if id != 0 {
            let start = id as usize - 1;
            let entry = self.previous.get(start)?;
            let value = entry.value.downcast_ref::<Arc<T>>()?.clone();
            self.budget = self
                .budget
                .checked_sub(entry.span.checked_mul(size_of::<Entry>())?)?;
            self.next
                .extend_from_slice(self.previous.get(start..start + entry.span)?);
            return Some(value);
        }
        let slot = self.next.len();
        self.next.push(Entry {
            value: Rc::new(()),
            span: 0,
        });
        let value = read(self)?;
        self.next[slot] = Entry {
            value: Rc::new(value.clone()),
            span: self.next.len() - slot,
        };
        Some(value)
    }
}

macro_rules! numbers {
    ($($ty:ty),+) => {$(
        impl Wire for $ty {
            fn put(&self, out: &mut Output) {
                out.data.extend_from_slice(&self.to_le_bytes());
            }
            fn get(input: &mut Input<'_>) -> Option<Self> {
                Some(Self::from_le_bytes(input.take(size_of::<Self>())?.try_into().ok()?))
            }
        }
    )+};
}
numbers!(u8, u16, u32, i32, u64, i64, f32, f64, usize);

impl Wire for bool {
    fn put(&self, out: &mut Output) {
        u8::from(*self).put(out);
    }
    fn get(input: &mut Input<'_>) -> Option<Self> {
        match u8::get(input)? {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }
}

impl Wire for NonZeroU16 {
    fn put(&self, out: &mut Output) {
        self.get().put(out);
    }
    fn get(input: &mut Input<'_>) -> Option<Self> {
        Self::new(u16::get(input)?)
    }
}

impl Wire for () {
    fn put(&self, _: &mut Output) {}
    fn get(_: &mut Input<'_>) -> Option<Self> {
        Some(())
    }
}

impl<A: Wire, B: Wire> Wire for (A, B) {
    fn put(&self, out: &mut Output) {
        self.0.put(out);
        self.1.put(out);
    }
    fn get(input: &mut Input<'_>) -> Option<Self> {
        Some((A::get(input)?, B::get(input)?))
    }
}

impl<T: Wire> Wire for Option<T> {
    fn put(&self, out: &mut Output) {
        self.is_some().put(out);
        if let Some(value) = self {
            value.put(out);
        }
    }
    fn get(input: &mut Input<'_>) -> Option<Self> {
        Some(if bool::get(input)? {
            Some(T::get(input)?)
        } else {
            None
        })
    }
}

impl<T: Wire, E: Wire> Wire for Result<T, E> {
    fn put(&self, out: &mut Output) {
        self.is_ok().put(out);
        match self {
            Ok(v) => v.put(out),
            Err(e) => e.put(out),
        }
    }
    fn get(input: &mut Input<'_>) -> Option<Self> {
        Some(if bool::get(input)? {
            Ok(T::get(input)?)
        } else {
            Err(E::get(input)?)
        })
    }
}

impl<T: Wire> Wire for Box<T> {
    fn put(&self, out: &mut Output) {
        (**self).put(out);
    }
    fn get(input: &mut Input<'_>) -> Option<Self> {
        Some(Box::new(T::get(input)?))
    }
}

impl<T: Wire + 'static> Wire for Arc<T> {
    fn put(&self, out: &mut Output) {
        out.shared(self, |out| (**self).put(out));
    }
    fn get(input: &mut Input<'_>) -> Option<Self> {
        input.shared(|input| Some(Arc::new(T::get(input)?)))
    }
}

impl<T: Wire + 'static> Wire for Arc<[T]> {
    fn put(&self, out: &mut Output) {
        out.shared(self, |out| {
            (self.len() as u32).put(out);
            for v in self.iter() {
                v.put(out);
            }
        });
    }
    fn get(input: &mut Input<'_>) -> Option<Self> {
        input.shared(|input| Some(Vec::get(input)?.into()))
    }
}

impl<T: Wire> Wire for Vec<T> {
    fn put(&self, out: &mut Output) {
        (self.len() as u32).put(out);
        for v in self {
            v.put(out);
        }
    }
    fn get(input: &mut Input<'_>) -> Option<Self> {
        (0..input.count::<T>()?).map(|_| T::get(input)).collect()
    }
}

impl<K: Wire + Ord, V: Wire> Wire for BTreeMap<K, V> {
    fn put(&self, out: &mut Output) {
        (self.len() as u32).put(out);
        for (k, v) in self {
            k.put(out);
            v.put(out);
        }
    }
    fn get(input: &mut Input<'_>) -> Option<Self> {
        (0..input.count::<(K, V)>()?)
            .map(|_| <(K, V)>::get(input))
            .collect()
    }
}

impl<T: Wire + Ord> Wire for BTreeSet<T> {
    fn put(&self, out: &mut Output) {
        (self.len() as u32).put(out);
        for v in self {
            v.put(out);
        }
    }
    fn get(input: &mut Input<'_>) -> Option<Self> {
        (0..input.count::<T>()?).map(|_| T::get(input)).collect()
    }
}

fn put_bytes(out: &mut Output, bytes: &[u8]) {
    // 不为超出管道容量的帧追加大块像素或正文。
    if out.overflow || bytes.len() > MAX_SNAPSHOT.saturating_sub(out.data.len()) {
        out.overflow = true;
        return;
    }
    (bytes.len() as u32).put(out);
    out.data.extend_from_slice(bytes);
}

impl Wire for Box<[u8]> {
    fn put(&self, out: &mut Output) {
        put_bytes(out, self);
    }
    fn get(input: &mut Input<'_>) -> Option<Self> {
        let n = input.count::<u8>()?;
        Some(input.take(n)?.into())
    }
}

impl Wire for String {
    fn put(&self, out: &mut Output) {
        put_bytes(out, self.as_bytes());
    }
    fn get(input: &mut Input<'_>) -> Option<Self> {
        let n = input.count::<u8>()?;
        Some(std::str::from_utf8(input.take(n)?).ok()?.to_owned())
    }
}

impl Wire for Box<str> {
    fn put(&self, out: &mut Output) {
        put_bytes(out, self.as_bytes());
    }
    fn get(input: &mut Input<'_>) -> Option<Self> {
        Some(String::get(input)?.into())
    }
}

impl Wire for Arc<str> {
    fn put(&self, out: &mut Output) {
        out.shared(self, |out| put_bytes(out, self.as_bytes()));
    }
    fn get(input: &mut Input<'_>) -> Option<Self> {
        input.shared(|input| Some(String::get(input)?.into()))
    }
}

impl Wire for PathBuf {
    fn put(&self, out: &mut Output) {
        self.as_os_str().encode_wide().collect::<Vec<_>>().put(out);
    }
    fn get(input: &mut Input<'_>) -> Option<Self> {
        let units = Vec::<u16>::get(input)?;
        (!units.contains(&0)).then(|| OsString::from_wide(&units).into())
    }
}

mod schema;

#[cfg(test)]
mod tests {
    use super::*;
    use island_core::prefs::{
        PrefsPage,
        window::{Command, Session, Snapshot},
    };

    #[test]
    fn theme_choice_round_trips_in_commands_and_snapshots() -> io::Result<()> {
        use island_core::prefs::window::ThemeChoice;

        let mut out = Output::default();
        let mut inbox = Inbox::default();
        for choice in [
            ThemeChoice::Auto,
            ThemeChoice::Builtin,
            ThemeChoice::Plugin("auto".into()),
        ] {
            let mut bytes = Vec::new();
            Output::default().send(
                &mut bytes,
                &Up::Batch(1, vec![Command::Theme(choice.clone())]),
                MAX_COMMAND,
                false,
            )?;
            let Up::Batch(_, commands) = Up::read(&mut bytes.as_slice())? else {
                panic!()
            };
            assert!(matches!(&commands[..], [Command::Theme(got)] if *got == choice));
            let mut snapshot = Snapshot::default();
            snapshot.environment.theme = choice.clone();
            bytes.clear();
            out.down(&mut bytes, &Down::Data(Box::new((1, snapshot))))?;
            let Down::Data(data) = inbox.down(&mut bytes.as_slice())? else {
                panic!()
            };
            assert_eq!(data.1.environment.theme, choice);
        }
        Ok(())
    }

    #[test]
    fn activation_targets_and_store_commands_round_trip() -> io::Result<()> {
        use island_core::prefs::{
            store::{Action, Item},
            window::Target,
        };
        let paths = vec![PathBuf::from(r"C:\插件\一.island"), "二.island".into()];
        let targets = [
            (1, Target::Welcome),
            (2, Target::Settings("test".into())),
            (3, Target::PluginUpdates),
            (4, Target::Import(paths.clone())),
        ];
        let mut pipe = std::collections::VecDeque::new();
        let mut out = Output::default();
        let start = Down::Start("test".into(), Target::Home, None, None);
        out.down(&mut pipe, &start)?;
        for (id, target) in targets.clone() {
            out.down(&mut pipe, &Down::Activate(id, target))?;
        }
        let mut inbox = Inbox::default();
        assert!(matches!(
            inbox.down(&mut pipe)?,
            Down::Start(_, Target::Home, _, _)
        ));
        for expected in targets {
            let Down::Activate(id, target) = inbox.down(&mut pipe)? else {
                panic!()
            };
            assert_eq!((id, target), expected);
        }
        out.send(&mut pipe, &Up::Activated(1), MAX_COMMAND, false)?;
        assert!(matches!(Up::read(&mut pipe)?, Up::Activated(1)));

        let tickets = vec!["a".repeat(64), "b".repeat(64)];
        let commands = vec![
            Command::Store(Action::InstallSelected(tickets.clone())),
            Command::Store(Action::Import(paths.clone())),
            Command::Store(Action::InstallLocal(tickets.clone())),
            Command::Store(Action::ShowScreenshots(false)),
            Command::Store(Action::PluginAutoUpdate("probe".into(), true)),
            Command::Store(Action::Uninstall {
                id: "probe".into(),
                clear_storage: true,
            }),
            Command::PumpStats(true),
        ];
        out.send(&mut pipe, &Up::Batch(1, commands), MAX_COMMAND, false)?;
        let Up::Batch(1, commands) = Up::read(&mut pipe)? else {
            panic!()
        };
        assert!(matches!(&commands[..], [
            Command::Store(Action::InstallSelected(got)),
            Command::Store(Action::Import(p)),
            Command::Store(Action::InstallLocal(local)),
            Command::Store(Action::ShowScreenshots(false)),
            Command::Store(Action::PluginAutoUpdate(id, true)),
            Command::Store(Action::Uninstall { id: removed, clear_storage: true }),
            Command::PumpStats(true)
        ] if got == &tickets && p == &paths && local == &tickets && id == "probe" && removed == id));

        let mut snapshot = Snapshot::default();
        snapshot.environment.pump_stats = true;
        Arc::make_mut(&mut snapshot.store).imports.push(Item {
            source: "一.island".into(),
            ticket: tickets[0].clone(),
            ..Default::default()
        });
        out.down(&mut pipe, &Down::Data(Box::new((1, snapshot))))?;
        let Down::Data(data) = inbox.down(&mut pipe)? else {
            panic!()
        };
        assert!(data.1.environment.pump_stats);
        let imported = &data.1.store.imports[0];
        assert_eq!(imported.ticket, tickets[0]);
        assert_eq!(imported.source, "一.island");
        Ok(())
    }

    #[test]
    fn preview_pager_keeps_manual_pages_and_unpaginated_grid_items() -> io::Result<()> {
        use island_core::{
            prefs::PreviewResponse,
            view::{Grid, MAX_GRID_ITEMS, TextStyle, View, ViewKind},
        };

        let grid = Grid {
            min_w: 100.,
            min_h: 56.,
            spacing: 8.5,
        };
        for (grid, count) in [(None, 2), (Some(grid), MAX_GRID_ITEMS)] {
            let mut preview = PreviewResponse {
                views: Default::default(),
                accent: None,
            };
            // 偏好进程按自己的内框重排，管道必须传完所有子项，不能按手排页数截断。
            preview.views.expanded.bottom = Some(View::new(ViewKind::Pager {
                pages: (1..=count)
                    .map(|i| View::text(&i.to_string(), TextStyle::Label))
                    .collect(),
                grid,
                initial_page: u8::from(grid.is_none()),
                open_from: Default::default(),
                notify: grid.is_none(),
                generation: 42,
            }));
            let mut bytes = Vec::new();
            Output::default().send(&mut bytes, &preview, MAX_SNAPSHOT, false)?;
            let got: PreviewResponse = read(&mut bytes.as_slice(), MAX_SNAPSHOT, &[], &mut vec![])?;
            assert_eq!(got, preview);
        }
        Ok(())
    }

    #[test]
    fn preview_clock_bindings_share_one_sample_and_arrive_frozen() {
        use island_core::clock::{Clock, ProgressBinding};
        let clock = Clock::new(Duration::ZERO, 0., 2.).unwrap();
        let mut out = Output {
            sample_time: Duration::from_millis(250),
            ..Default::default()
        };
        let pair = (
            clock.progress(0., 1000.).unwrap(),
            clock.progress(0., 2000.).unwrap(),
        );
        pair.put(&mut out);
        assert_eq!(out.data.len(), 2 * size_of::<f32>());
        let mut bytes = (out.data.len() as u32).to_le_bytes().to_vec();
        bytes.extend(out.data);
        let (a, b): (ProgressBinding, ProgressBinding) =
            read(&mut bytes.as_slice(), 1024, &[], &mut vec![]).unwrap();
        assert_eq!(a, ProgressBinding::fixed(0.5));
        assert_eq!(b, ProgressBinding::fixed(0.25));
        for invalid in [-0.1f32, 1.1, f32::NAN] {
            bytes[4..8].copy_from_slice(&invalid.to_le_bytes());
            assert!(
                read::<(ProgressBinding, ProgressBinding)>(
                    &mut bytes.as_slice(),
                    1024,
                    &[],
                    &mut vec![]
                )
                .is_err()
            );
        }
    }

    #[test]
    fn rebuilding_a_preview_samples_reused_spans_with_the_new_reading() {
        use island_core::{
            clock::{Clock, ProgressBinding},
            view::{TextSpan, TextStyle, View, ViewKind},
        };
        let p = Clock::new(Duration::ZERO, 0., 1.)
            .unwrap()
            .progress(0., 1000.)
            .unwrap();
        let mut label = View::text("go", TextStyle::Title);
        let ViewKind::Text(t) = &mut label.kind else {
            unreachable!()
        };
        t.spans = [TextSpan {
            range: 0..2,
            color: None,
            highlight: false,
            progress: Some(p),
        }]
        .into();
        let mut out = Output::default();
        let mut previous = Vec::new();
        for ms in [250, 750] {
            out.sample_time = Duration::from_millis(ms);
            out.data.clear();
            out.next = Sent::default();
            (label.clone(), p).put(&mut out);
            let mut bytes = (out.data.len() as u32).to_le_bytes().to_vec();
            bytes.extend_from_slice(&out.data);
            let mut next = vec![];
            let (label, reading): (View, ProgressBinding) =
                read(&mut bytes.as_slice(), 1024, &previous, &mut next).unwrap();
            let ViewKind::Text(t) = label.kind else {
                unreachable!()
            };
            assert_eq!(reading, ProgressBinding::fixed(ms as f32 / 1000.));
            assert_eq!(t.spans[0].progress, Some(reading));
            previous = next;
            out.previous = std::mem::take(&mut out.next);
        }
    }

    #[test]
    fn oversized_page_reports_inline_and_the_next_snapshot_recovers() -> io::Result<()> {
        use island_core::prefs::{PrefsImage, PrefsNode, Subpage};
        use island_core::view::DecodedImage;
        let mut out = Output::default();
        let mut inbox = Inbox::default();
        let mut snapshot = Snapshot::default();
        let page = Arc::new(PrefsPage {
            tabs: vec![Subpage {
                id: "test".into(),
                title: "图".into(),
                actions: vec![],
                children: vec![PrefsNode::Image(PrefsImage {
                    alt: "图".into(),
                    source: Arc::new(DecodedImage {
                        natural: (64, 64),
                        width: 64,
                        height: 64,
                        source_hash: 1,
                        opaque: true,
                        bgra: vec![255; 64 * 64 * 4].into_boxed_slice(),
                    }),
                })],
            }],
            subview: None,
        });
        snapshot.session = Some(Session {
            id: 1,
            plugin: "test".into(),
            page: Some(page.clone()),
            error: None,
        });
        // 缩小测试管道模拟超限，再发送同一页面，不能复用被丢弃帧中的图片序号。
        for (seq, limit) in [(1, 4096), (2, MAX_SNAPSHOT), (3, MAX_SNAPSHOT)] {
            let mut bytes = Vec::new();
            out.down_limited(
                &mut bytes,
                &Down::Data(Box::new((seq, snapshot.clone()))),
                limit,
            )?;
            let Down::Data(data) = inbox.down(&mut bytes.as_slice())? else {
                panic!()
            };
            assert_eq!(data.0, seq);
            let session = data.1.session.unwrap();
            if seq == 1 {
                assert!(session.page.is_none() && session.error.is_some());
            } else {
                assert_eq!(session.page.as_ref(), Some(&page));
                assert!(session.error.is_none());
            }
        }
        Ok(())
    }

    #[test]
    fn large_preview_keeps_its_aspect_and_shares_one_thumbnail() {
        use island_core::view::{DecodedImage, Image, ImageFit};
        let image = Image {
            source: Arc::new(DecodedImage {
                natural: (8, 4),
                width: 8,
                height: 4,
                source_hash: 7,
                opaque: false,
                bgra: (0..128).collect(),
            }),
            size: None,
            corner: None,
            fit: ImageFit::Contain,
        };
        // 只剩 16 字节时，超预算的两次引用应共用一张 2×1 的缩略图。
        let mut out = Output {
            preview_bytes: MAX_SNAPSHOT / 4 - 16,
            ..Default::default()
        };
        (image.clone(), image).put(&mut out);
        let mut bytes = (out.data.len() as u32).to_le_bytes().to_vec();
        bytes.extend(out.data);
        let (a, b): (Image, Image) = read(&mut bytes.as_slice(), 1024, &[], &mut vec![]).unwrap();
        assert!(Arc::ptr_eq(&a.source, &b.source));
        assert_eq!(a.source.natural, (8, 4));
        assert_eq!((a.source.width, a.source.height), (2, 1));
        assert_eq!(&*a.source.bgra, &[72, 73, 74, 75, 88, 89, 90, 91]);
    }

    #[test]
    fn reused_container_preserves_nested_objects_across_a_rebuild() {
        let mut out = Output::default();
        let mut previous = vec![];
        let mut transfer = |value: Arc<Vec<Arc<str>>>| {
            let mut bytes = Vec::new();
            out.send(&mut bytes, &value, 1024, true).unwrap();
            let mut next = vec![];
            let result: Arc<Vec<Arc<str>>> =
                read(&mut bytes.as_slice(), 1024, &previous, &mut next).unwrap();
            previous = next;
            result
        };
        let original = Arc::new(vec![Arc::from("a"), Arc::from("b")]);
        let first = transfer(original.clone());
        let same = transfer(original.clone());
        assert!(Arc::ptr_eq(&first, &same));
        let changed = transfer(Arc::new(vec![original[1].clone(), Arc::from("c")]));
        assert!(Arc::ptr_eq(&first[1], &changed[0]));
    }

    #[test]
    fn refresh_keeps_page_and_preview_but_delivers_new_errors() {
        use island_core::{
            activity::ChannelId,
            prefs::{PrefsNode, PreviewResponse, Subpage},
            theme::palette::{Role, SurfaceId, Usage},
            view::{
                CanvasBrush, CanvasGradient, CanvasOp, Color, GradientKind, Rect, TextStyle, View,
                ViewKind,
            },
        };
        let mut preview = PreviewResponse {
            views: Default::default(),
            accent: None,
        };
        let tile = CanvasOp::Rect {
            rect: Rect::new(0., 0., 48., 26.),
            color: CanvasBrush::Gradient(Arc::new(CanvasGradient {
                kind: GradientKind::Linear {
                    from: (0., 0.),
                    to: (48., 0.),
                },
                stops: (0..=256)
                    .map(|i| (i as f32 / 256., Color::TEXT_PRIMARY))
                    .collect(),
            })),
            corner: 0.,
        };
        let tile = CanvasOp::Clip {
            rect: Rect::new(0., 0., 48., 26.),
            ops: [tile].into(),
        };
        let mut body = View::new(ViewKind::ScrollText {
            content: "预览🙂\r\n\n".repeat(300).into(),
            style: TextStyle::Caption,
            color: Some(Color {
                role: Role::Adaptive,
                usage: Usage::Text,
                ..Color::rgba(0x12345678)
            }),
            generation: 42,
        });
        // 预览跨进程传的是未解析的 View；同色值的引用不能在传输时丢掉用途。
        body = View::hstack(0., vec![body]);
        body.common.surface = SurfaceId::Warning;
        body.common.tint = Some(Color::semantic(Role::Accent));
        preview.views.expanded.background = Some(View::canvas(48., 26., [tile]).key("reader"));
        preview.views.expanded.bottom = Some(body.key("reader"));
        let previews =
            BTreeMap::from([(ChannelId::new("fixture", "reader"), Ok(Arc::new(preview)))]);
        let mut snapshot = Snapshot {
            previews: previews.clone(),
            error: Some("写入失败".into()),
            session: Some(Session {
                id: 15,
                plugin: "fixture".into(),
                error: None,
                page: Some(Arc::new(PrefsPage {
                    tabs: vec![Subpage {
                        id: "guide".into(),
                        title: "说明".into(),
                        actions: vec![],
                        children: vec![
                            PrefsNode::With {
                                id: None,
                                disabled: false,
                                style: island_core::prefs::PrefsTextStyle {
                                    font: Some("Microsoft YaHei UI".into()),
                                    font_size: Some(15.5),
                                    selectable: Some(false),
                                },
                                node: Box::new(PrefsNode::Markdown("**专注**\n\n计划".into())),
                            },
                            PrefsNode::Text("x = 1".into()),
                        ],
                    }],
                    subview: None,
                })),
            }),
            ..Default::default()
        };
        let mut out = Output::default();
        let mut inbox = Inbox::default();
        let mut transfer = |s| {
            let mut bytes = Vec::new();
            out.down(&mut bytes, &Down::Data(Box::new((1, s)))).unwrap();
            let Down::Data(data) = inbox.down(&mut bytes.as_slice()).unwrap() else {
                panic!()
            };
            assert_eq!(data.1.previews, previews);
            (data.1.session.unwrap().page.unwrap(), data.1.error.unwrap())
        };
        let (page, error) = transfer(snapshot.clone());
        assert_eq!(
            Some(&page),
            snapshot.session.as_ref().unwrap().page.as_ref()
        );
        let (same, old) = transfer(snapshot.clone());
        assert!(Arc::ptr_eq(&page, &same) && Arc::ptr_eq(&error, &old));
        snapshot.error = Some("写入失败".into());
        let (same, new) = transfer(snapshot);
        assert!(Arc::ptr_eq(&page, &same) && !Arc::ptr_eq(&error, &new));
    }

    #[test]
    fn reject_truncated_and_oversized_commands_before_dispatch() {
        use island_core::stage::WindowMode::{Fullscreen, Maximized};
        let scale = island_core::IslandScale::fixed(125).unwrap();
        let threshold = island_core::MinimalThreshold::fixed(30).unwrap();
        let commands = vec![
            Command::WindowHide(Fullscreen, true),
            Command::AllowApp(Maximized, "app.exe".into(), true),
            Command::MinimalThreshold(threshold),
            Command::Scale(scale),
        ];
        let mut bytes = Vec::new();
        Output::default()
            .send(&mut bytes, &Up::Batch(5, commands), MAX_COMMAND, false)
            .unwrap();
        assert!(
            matches!(Up::read(&mut bytes.as_slice()), Ok(Up::Batch(5, commands))
            if matches!(&commands[..], [Command::WindowHide(Fullscreen, true), Command::AllowApp(Maximized, app, true), Command::MinimalThreshold(t), Command::Scale(s)]
                if app == "app.exe" && *t == threshold && *s == scale))
        );
        // 最后一字节是手动百分比。损坏的值须在派发整批命令前拒绝。
        *bytes.last_mut().unwrap() = 0;
        assert!(Up::read(&mut bytes.as_slice()).is_err());
        bytes.pop();
        assert!(Up::read(&mut bytes.as_slice()).is_err());
        assert_eq!(
            Up::read(&mut &u32::MAX.to_le_bytes()[..])
                .err()
                .unwrap()
                .kind(),
            INVALID
        );
    }
}
