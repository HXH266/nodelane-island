//! A single cancellable, one-shot timer per host. Updating a deadline does not wake
//! the waiter. Only an expiry or host shutdown signals the timer.
use crate::{HostError, mailbox::Sender};
use std::{
    collections::HashMap,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::{HANDLE, WAIT_OBJECT_0},
    System::Threading::{
        CancelWaitableTimer, CreateWaitableTimerW, INFINITE, SetWaitableTimer, WaitForSingleObject,
    },
};

pub(crate) const LIMIT: Duration = Duration::from_secs(2);

struct Generation {
    sender: Sender,
    // Taken on expiry. The next dispatch or return from an exempt wait starts a new interval.
    deadline: Option<Instant>,
    dispatch_expired: bool,
    // Completion can win the schedule lock just after expiry, before the waiter runs.
    detected: u64,
    queued: u64,
}

impl Generation {
    fn expire(&mut self, now: Instant) {
        if self.deadline.take_if(|at| *at <= now).is_some() {
            // 同批 Lua 回调或 FXC 即使迟到返回，也不能重新覆盖已回收的主题。
            self.dispatch_expired = true;
            self.detected += 1;
        }
    }
}

#[derive(Default)]
struct Schedule {
    generations: HashMap<u64, Generation>,
    armed: Option<Instant>,
    closed: bool,
    #[cfg(test)]
    arms: usize,
    #[cfg(test)]
    wakes: usize,
}

pub(crate) struct Watchdog {
    timer: OwnedHandle,
    schedule: Mutex<Schedule>,
}

impl Watchdog {
    pub fn start() -> Result<Arc<Self>, HostError> {
        // SAFETY: This unnamed synchronization timer is owned until the waiter exits.
        let timer =
            unsafe { OwnedHandle::from_raw_handle(CreateWaitableTimerW(None, false, None)?.0) };
        let watchdog = Arc::new(Self {
            timer,
            schedule: Mutex::default(),
        });
        let worker = watchdog.clone();
        thread::Builder::new()
            .name("island-watchdog".into())
            .spawn(move || worker.run())?;
        Ok(watchdog)
    }

    pub fn register(&self, sender: Sender) {
        self.schedule
            .lock()
            .expect("watchdog schedule")
            .generations
            .insert(
                sender.state.handle,
                Generation {
                    sender,
                    deadline: None,
                    dispatch_expired: false,
                    detected: 0,
                    queued: 0,
                },
            );
    }

    pub fn remove(&self, handle: u64) {
        let mut schedule = self.schedule.lock().expect("watchdog schedule");
        if schedule
            .generations
            .remove(&handle)
            .is_some_and(|g| g.deadline.is_some() || g.detected != g.queued)
        {
            self.reschedule(&mut schedule, false);
        }
    }

    pub fn theme_epoch(&self, handle: u64) -> Option<u64> {
        let schedule = self.schedule.lock().expect("watchdog schedule");
        let g = schedule.generations.get(&handle)?;
        // 等待线程可能还未取得锁，FXC 返回时也要按真实截止时间检查。
        (!g.dispatch_expired && g.deadline.is_none_or(|at| at > Instant::now()))
            .then_some(g.detected)
    }

    pub fn update(&self, handle: u64, deadline: Option<Instant>, new_dispatch: bool) {
        let now = Instant::now();
        let mut schedule = self.schedule.lock().expect("watchdog schedule");
        let Some(g) = schedule.generations.get_mut(&handle) else {
            return;
        };
        let old = g.deadline;
        g.expire(now);
        // 背压或原生等待结束仍在同一批回调，只有回到消息泵才允许重新申请。
        if new_dispatch {
            g.dispatch_expired = false;
        }
        g.deadline = deadline;
        // An earlier one-shot already covers this deadline. Parking the last
        // executing generation cancels the timer.
        if deadline.is_some_and(|at| schedule.armed.is_some_and(|armed| armed <= at))
            || old == deadline
        {
            return;
        }
        self.reschedule(&mut schedule, false);
    }

    fn reschedule(&self, schedule: &mut Schedule, timer_fired: bool) {
        // A signal for an overdue interval is already due or in flight.
        if schedule.closed
            || schedule
                .generations
                .values()
                .any(|g| g.detected != g.queued)
        {
            return;
        }
        let next = schedule
            .generations
            .values()
            .filter_map(|g| g.deadline)
            .min();
        match next {
            Some(at) if timer_fired || schedule.armed.is_none_or(|armed| at < armed) => {
                self.arm(at);
                schedule.armed = Some(at);
                #[cfg(test)]
                {
                    schedule.arms += 1;
                }
            }
            None if schedule.armed.take().is_some() => {
                // SAFETY: This live timer is programmed and cancelled under the same lock.
                unsafe { CancelWaitableTimer(HANDLE(self.timer.as_raw_handle())) }
                    .expect("owned watchdog timer");
            }
            _ => (),
        }
    }

    fn arm(&self, at: Instant) {
        // Win32 negative due times are relative monotonic intervals in 100 ns units.
        let ticks = at
            .saturating_duration_since(Instant::now())
            .as_nanos()
            .div_ceil(100)
            .max(1);
        let due = -(ticks as i64); // at most LIMIT
        // SAFETY: The timer is owned, due is borrowed for this call, and no APC is installed.
        unsafe {
            SetWaitableTimer(
                HANDLE(self.timer.as_raw_handle()),
                &due,
                0,
                None,
                None,
                false,
            )
        }
        .expect("owned watchdog timer");
    }

    pub fn close(&self) {
        let mut schedule = self.schedule.lock().expect("watchdog schedule");
        schedule.closed = true;
        self.arm(Instant::now());
    }

    fn run(&self) {
        loop {
            // SAFETY: The waiter's Arc owns the synchronization timer throughout the wait.
            let result =
                unsafe { WaitForSingleObject(HANDLE(self.timer.as_raw_handle()), INFINITE) };
            assert_eq!(result, WAIT_OBJECT_0, "owned watchdog timer");
            let mut schedule = self.schedule.lock().expect("watchdog schedule");
            if schedule.closed {
                return;
            }
            #[cfg(test)]
            {
                schedule.wakes += 1;
            }

            // An old signal may already be in flight when another thread cancels or
            // reprograms the timer. Always decide from the current absolute deadlines.
            let now = Instant::now();
            let mut expired = Vec::new();
            for g in schedule.generations.values_mut() {
                g.expire(now);
                if g.queued != g.detected {
                    expired.push((g.sender.clone(), g.queued..g.detected));
                    g.queued = g.detected;
                }
            }
            self.reschedule(&mut schedule, true);
            drop(schedule);
            for (sender, episodes) in expired {
                sender.report_watchdog(episodes);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{GenerationState, ISLAND_API, mailbox::Outbox};
    use std::sync::atomic::Ordering;
    use windows::Win32::{Foundation::WAIT_TIMEOUT, System::Threading::GetCurrentThreadId};

    #[test]
    fn callback_burst_shares_one_timer_and_parking_or_busy_cancels_the_last_deadline() {
        let watchdog = Watchdog::start().unwrap();
        let state = GenerationState::register(
            "dispatch",
            Default::default(),
            &watchdog,
            Arc::default(),
            Arc::default(),
            Arc::default(),
        )
        .unwrap();
        // SAFETY: GetCurrentThreadId takes no arguments and identifies this fixture's owner.
        let owner = unsafe { GetCurrentThreadId() };
        state.thread_id.store(owner, Ordering::Release);
        let out = Arc::new(Outbox::new().unwrap());
        watchdog.register(out.sender(state.clone()));
        let counts = || {
            let s = watchdog.schedule.lock().unwrap();
            (s.armed.is_some(), s.arms, s.wakes)
        };
        let foreign = |mark: extern "C" fn(u64)| {
            let handle = state.handle;
            thread::spawn(move || mark(handle)).join().unwrap();
        };
        foreign(ISLAND_API.busy_begin);
        assert_eq!(state.busy_depth.load(Ordering::Acquire), 0);
        foreign(ISLAND_API.busy_end);
        assert!(state.busy_for().is_none());
        // SAFETY: state owns its inbox event throughout this nonblocking wait.
        let inbox = unsafe { WaitForSingleObject(state.inbox.handle(), 0) };
        assert_eq!(inbox, WAIT_TIMEOUT);
        assert_eq!(counts(), (false, 0, 0));
        {
            let _batch = state.enter_dispatch();
            let deadline = || watchdog.schedule.lock().unwrap().generations[&state.handle].deadline;
            let batch_deadline = deadline().unwrap();
            for _ in 0..4096 {
                state.executing(|| {});
            }
            assert_eq!(deadline(), Some(batch_deadline));
            assert_eq!(counts(), (true, 1, 0));
        }
        assert_eq!(counts(), (false, 1, 0));
        thread::sleep(LIMIT + Duration::from_millis(250));
        assert_eq!(counts(), (false, 1, 0));
        state.executing(|| {
            foreign(ISLAND_API.busy_begin);
            assert!(state.busy_for().is_some());
            (ISLAND_API.busy_begin)(state.handle);
            foreign(ISLAND_API.busy_end);
            assert_eq!(state.busy_depth.load(Ordering::Acquire), 1);
            assert_eq!(counts(), (false, 2, 0));
            thread::sleep(LIMIT + Duration::from_millis(250));
            assert_eq!(counts(), (false, 2, 0));
            (ISLAND_API.busy_end)(state.handle);
            assert_eq!(counts(), (true, 3, 0));
        });
        assert_eq!(counts(), (false, 3, 0));
        state.stop();
        watchdog.close();
    }
}
