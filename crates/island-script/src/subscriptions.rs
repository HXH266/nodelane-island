//! Plugin-thread registrations. Callbacks are cloned out before entering Lua so that
//! any callback can cancel itself, cancel a sibling, or register another subscription.
use crate::{GenerationState, mailbox::wait_ms, native::handle_value};
use mlua::{Function, Lua, Table, Value};
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    rc::Rc,
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::{DUPLICATE_HANDLE_OPTIONS, DuplicateHandle, HANDLE},
    System::{
        SystemServices::MAXIMUM_WAIT_OBJECTS,
        Threading::{GetCurrentProcess, INFINITE, SYNCHRONIZATION_SYNCHRONIZE},
        WindowsProgramming::PUBLIC_OBJECT_TYPE_INFORMATION,
    },
};
use windows::{
    Wdk::Foundation::{NtQueryObject, ObjectTypeInformation},
    core::w,
};

fn is_process(handle: &OwnedHandle) -> bool {
    // 副本仅有 SYNCHRONIZE 权限，不能用 GetProcessId。第二段空间容纳随结构返回的类型名。
    let mut info = [PUBLIC_OBJECT_TYPE_INFORMATION::default(); 2];
    // SAFETY: 订阅持有副本。查询成功后 TypeName 指向本地对齐缓冲区，Length 按字节计。
    unsafe {
        let status = NtQueryObject(
            Some(HANDLE(handle.as_raw_handle())),
            ObjectTypeInformation,
            Some(info.as_mut_ptr().cast()),
            size_of_val(&info) as u32,
            None,
        );
        let name = info[0].TypeName;
        let process = w!("Process");
        let process = process.as_wide();
        status.is_ok()
            && usize::from(name.Length) == size_of_val(process)
            && std::slice::from_raw_parts(name.Buffer.0, process.len()) == process
    }
}

enum Source {
    Event(String),
    Notifications,
    Timer {
        at: Instant,
        period: Option<Duration>,
    },
    Wait {
        handle: OwnedHandle,
        once: bool,
        process: bool,
    },
}

pub(crate) struct Subscriptions {
    state: Arc<GenerationState>,
    next: Cell<u64>,
    entries: RefCell<BTreeMap<u64, (Source, Function)>>,
}

impl Subscriptions {
    pub fn install(
        lua: &Lua,
        island: &Table,
        state: Arc<GenerationState>,
        key: String,
    ) -> mlua::Result<Rc<Self>> {
        let subscriptions = Rc::new(Self {
            state,
            next: Cell::default(),
            entries: RefCell::default(),
        });
        crate::clock::install(lua, island, Rc::downgrade(&subscriptions))?;
        for (name, repeat) in [("after", false), ("every", true)] {
            let subs = subscriptions.clone();
            island.set(
                name,
                lua.create_function(move |lua, (ms, f): (f64, Function)| {
                    let interval = Duration::try_from_secs_f64(ms / 1000.0).map_err(|_| {
                        mlua::Error::runtime("expected a nonnegative timer interval in ms")
                    })?;
                    if repeat && interval.is_zero() {
                        return Err(mlua::Error::runtime("every requires a positive interval"));
                    }
                    let at = Instant::now()
                        .checked_add(interval)
                        .ok_or_else(|| mlua::Error::runtime("timer deadline is out of range"))?;
                    subs.add(
                        lua,
                        Source::Timer {
                            at,
                            period: repeat.then_some(interval),
                        },
                        f,
                    )
                })?,
            )?;
        }
        let subs = subscriptions.clone();
        island.set(
            "on",
            lua.create_function(move |lua, (name, f): (String, Function)| {
                subs.add(lua, Source::Event(name), f)
            })?,
        )?;
        let subs = subscriptions.clone();
        let notifications = lua.create_table()?;
        notifications.set("key", key.as_str())?;
        notifications.set(
            "watch",
            lua.create_function(move |lua, (options, f): (Table, Function)| {
                let source = match (
                    options.raw_get::<Value>("source")?,
                    crate::ui::flag(&options, "fallback")?.unwrap_or(false),
                    crate::ui::flag(&options, "all")?.unwrap_or(false),
                ) {
                    (Value::String(name), false, false)
                        if crate::notifications::valid_source(&name.to_str()?) =>
                    {
                        Some(name.to_str()?.to_string())
                    }
                    (Value::Nil, true, false) => None,
                    (Value::Nil, false, true) => Some(crate::notifications::ALL.to_owned()),
                    _ => {
                        return Err(mlua::Error::runtime(
                            "notifications.watch 须从 source、fallback=true 和 all=true 中选一项",
                        ));
                    }
                };
                let default_enabled = crate::ui::flag(&options, "default_enabled")?;
                if source.is_none() && default_enabled.is_some() {
                    return Err(mlua::Error::runtime("fallback 不能指定 default_enabled"));
                }
                if matches!(source.as_deref(), None | Some(crate::notifications::ALL))
                    && (options.contains_key("activation_keys")?
                        || options.contains_key("activation_origins")?)
                {
                    return Err(mlua::Error::runtime(
                        "activation_keys 和 activation_origins 仅用于具体来源",
                    ));
                }
                let list = |key: &str, valid: fn(&str) -> bool| {
                    let Some(array) = options.raw_get::<Option<Table>>(key)? else {
                        return Ok(Vec::new());
                    };
                    crate::ui::read_array(array, |v: Value| {
                        if let Value::String(s) = v {
                            let value = s.to_str()?.to_ascii_lowercase();
                            if valid(&value) {
                                return Ok(value);
                            }
                        }
                        Err(mlua::Error::runtime(format!("{key} 含无效条目")))
                    })
                };
                let activation = crate::notifications::Activation {
                    keys: list("activation_keys", crate::notifications::marker)?,
                    origins: list("activation_origins", crate::notifications::valid_origin)?,
                };
                let id = subs.next.get();
                let ticket = subs.add(lua, Source::Notifications, f)?;
                subs.state.notifications.add(
                    &subs.state,
                    id,
                    key.clone(),
                    source,
                    default_enabled.unwrap_or(false),
                    activation,
                );
                subs.state.diagnostics.changed();
                Ok(ticket)
            })?,
        )?;
        island.set("notifications", notifications)?;
        for (name, once) in [("wait", false), ("wait_once", true)] {
            let subs = subscriptions.clone();
            island.set(
                name,
                lua.create_function(move |lua, (h, f): (Value, Function)| {
                    let count = subs
                        .entries
                        .borrow()
                        .values()
                        .filter(|(s, _)| matches!(s, Source::Wait { .. }))
                        .count();
                    // Win32 reserves a slot for the message queue and the pump owns the inbox slot.
                    if count >= MAXIMUM_WAIT_OBJECTS as usize - 2 {
                        return Err(mlua::Error::runtime("Win32 wait set is full"));
                    }
                    let h = HANDLE(handle_value(lua, h)? as *mut _);
                    let mut duplicate = HANDLE::default();
                    // SAFETY: DuplicateHandle validates the process-local kernel handle. The pump owns
                    // the duplicate for the subscription's lifetime, independent of the original.
                    let owned = unsafe {
                        let process = GetCurrentProcess();
                        DuplicateHandle(
                            process,
                            h,
                            process,
                            &mut duplicate,
                            SYNCHRONIZATION_SYNCHRONIZE.0,
                            false,
                            DUPLICATE_HANDLE_OPTIONS::default(),
                        )
                        .map_err(mlua::Error::external)?;
                        OwnedHandle::from_raw_handle(duplicate.0)
                    };
                    subs.add(
                        lua,
                        Source::Wait {
                            process: is_process(&owned),
                            handle: owned,
                            once,
                        },
                        f,
                    )
                })?,
            )?;
        }
        Ok(subscriptions)
    }

    pub(crate) fn once(
        self: &Rc<Self>,
        lua: &Lua,
        at: Option<Instant>,
        f: Function,
    ) -> mlua::Result<Table> {
        if !self.state.is_active() {
            return Err(mlua::Error::runtime("plugin generation has retired"));
        }
        if let Some(at) = at {
            return self.add(lua, Source::Timer { at, period: None }, f);
        }
        // 暂停的不可变时钟永远不会到达未来目标；返回可取消句柄，不保留回调或唤醒消息泵。
        let ticket = lua.create_table()?;
        ticket.set("cancel", lua.create_function(|_, _: Table| Ok(()))?)?;
        Ok(ticket)
    }

    fn add(self: &Rc<Self>, lua: &Lua, source: Source, f: Function) -> mlua::Result<Table> {
        let id = self.next.get();
        self.next.set(
            id.checked_add(1)
                .ok_or_else(|| mlua::Error::runtime("subscription ids exhausted"))?,
        );
        let weak = Rc::downgrade(self);
        let settings = matches!(&source, Source::Event(name) if name == "settings");
        let ticket = lua.create_table()?;
        ticket.set(
            "cancel",
            lua.create_function(move |_, _: Table| {
                if let Some(subs) = weak.upgrade()
                    && let Some((source, _)) = subs.entries.borrow_mut().remove(&id)
                {
                    if matches!(source, Source::Notifications) {
                        subs.state.notifications.remove(subs.state.handle, Some(id));
                        subs.state.diagnostics.changed();
                    } else if settings
                        && subs
                            .state
                            .settings_listeners
                            .fetch_sub(1, Ordering::Release)
                            == 1
                    {
                        subs.state.diagnostics.changed();
                    }
                }
                Ok(())
            })?,
        )?;
        self.entries.borrow_mut().insert(id, (source, f));
        if settings
            && self
                .state
                .settings_listeners
                .fetch_add(1, Ordering::Release)
                == 0
        {
            self.state.diagnostics.changed();
        }
        Ok(ticket)
    }

    pub fn listeners(&self, name: &str) -> Vec<u64> {
        self.entries
            .borrow()
            .iter()
            .filter_map(|(&id, (s, _))| matches!(s, Source::Event(n) if n == name).then_some(id))
            .collect()
    }

    pub fn notifications(&self) -> Vec<u64> {
        self.entries
            .borrow()
            .iter()
            .filter_map(|(&id, (s, _))| matches!(s, Source::Notifications).then_some(id))
            .collect()
    }

    pub fn callback(&self, id: u64) -> Option<Function> {
        self.entries.borrow().get(&id).map(|(_, f)| f.clone())
    }

    pub fn fire_wait(&self, id: u64) -> Option<(Function, bool)> {
        let mut entries = self.entries.borrow_mut();
        let (Source::Wait { process, once, .. }, f) = entries.get(&id)? else {
            return None;
        };
        let result = (f.clone(), *process);
        // 一次性等待和进程退出都在调用 Lua 前释放槽位，回调可立即重新注册。
        if *once || *process {
            entries.remove(&id);
        }
        Some(result)
    }

    pub fn due(&self, now: Instant, ids: &mut Vec<u64>) {
        ids.clear();
        ids.extend(self.entries.borrow().iter().filter_map(|(&id, (s, _))| {
            matches!(s, Source::Timer { at, .. } if *at <= now).then_some(id)
        }));
    }

    pub fn fire_timer(&self, id: u64) -> Option<Function> {
        let mut entries = self.entries.borrow_mut();
        let (Source::Timer { at, period }, f) = entries.get_mut(&id)? else {
            return None;
        };
        let callback = f.clone();
        if let Some(next) = period.and_then(|p| Instant::now().checked_add(p)) {
            *at = next;
        } else {
            entries.remove(&id);
        }
        Some(callback)
    }

    /// Only borrowed by the owning thread between callbacks. No Lua runs while the
    /// kernel is waiting. The inbox retains its own handle for the entire generation.
    pub fn wait_set(
        &self,
        inbox: HANDLE,
        last_wait: Option<u64>,
        handles: &mut Vec<HANDLE>,
        ids: &mut Vec<u64>,
    ) -> u32 {
        handles.clear();
        ids.clear();
        let mut deadline: Option<Instant> = None;
        for (&id, (s, _)) in self.entries.borrow().iter() {
            match s {
                Source::Wait { handle, .. } => {
                    handles.push(HANDLE(handle.as_raw_handle()));
                    ids.push(id);
                }
                Source::Timer { at, .. } => {
                    deadline = Some(deadline.map_or(*at, |old| old.min(*at)))
                }
                Source::Event(_) | Source::Notifications => (),
            }
        }
        // The kernel selects the first signaled handle. Rotate external registrations so that
        // even a permanently signaled manual-reset event cannot starve another subscription.
        if let Some(last) = last_wait {
            let start = ids.partition_point(|&id| id <= last);
            ids.rotate_left(start);
            handles.rotate_left(start);
        }
        // The pump services the inbox on every wake, including wakes for external handles.
        handles.push(inbox);
        deadline.map_or(INFINITE, |at| {
            wait_ms(at.saturating_duration_since(Instant::now()))
        })
    }
}
