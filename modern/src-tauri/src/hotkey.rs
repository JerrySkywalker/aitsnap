// SPDX-License-Identifier: Apache-2.0

pub(crate) const SLOT_COUNT: usize = 8;
pub(crate) type Slots<T> = [T; SLOT_COUNT];

#[cfg(test)]
fn fixture_slots<T: Copy>(pair: [T; 2], remaining: T) -> Slots<T> {
    std::array::from_fn(|slot| pair.get(slot).copied().unwrap_or(remaining))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chord {
    modifiers: u32,
    key: u32,
}

impl Chord {
    pub fn parse(text: &str) -> Result<(Self, String), &'static str> {
        if text.len() > 40 {
            return Err("快捷键最多为 40 个字符。");
        }
        let parts: Vec<_> = text.split('+').map(str::trim).collect();
        let (key, modifiers) = parts.split_last().ok_or("请输入快捷键。")?;
        let key = key.to_ascii_uppercase();
        let mut flags = 0;
        for modifier in modifiers {
            let flag = match modifier.to_ascii_uppercase().as_str() {
                "ALT" => 1,
                "CTRL" => 2,
                "SHIFT" => 4,
                "WIN" => 8,
                _ => return Err("快捷键修饰键可选 Ctrl、Alt、Shift 或 Win。"),
            };
            if flags & flag != 0 {
                return Err("同一个修饰键只能使用一次。");
            }
            flags |= flag;
        }
        // Requiring Ctrl, Alt or Win protects ordinary typing and Shift selections.
        if flags & (1 | 2 | 8) == 0 {
            return Err("全局快捷键至少需要 Ctrl、Alt 或 Win。");
        }
        let key_code = match key.as_bytes() {
            [letter @ (b'A'..=b'Z' | b'0'..=b'9')] => u32::from(*letter),
            b"SPACE" => 0x20,
            b"PRINTSCREEN" => 0x2c,
            [b'F', ..] => {
                let digits = &key[1..];
                let number = digits
                    .parse::<u32>()
                    .ok()
                    .filter(|value| (1..=24).contains(value) && !digits.starts_with('0'));
                match number {
                    Some(12) => return Err("F12 是 Windows 保留键。"),
                    Some(number) => 0x70 + number - 1,
                    None => return Err("功能键应为 F1 至 F24。"),
                }
            }
            _ => return Err("主键应为 A–Z、0–9、F1–F24、Space 或 PrintScreen。"),
        };
        let mut canonical = String::new();
        for (name, flag) in [("Ctrl", 2), ("Alt", 1), ("Shift", 4), ("Win", 8)] {
            if flags & flag != 0 {
                canonical.push_str(name);
                canonical.push('+');
            }
        }
        canonical.push_str(match key.as_str() {
            "SPACE" => "Space",
            "PRINTSCREEN" => "PrintScreen",
            _ => &key,
        });
        Ok((
            Self {
                modifiers: flags,
                key: key_code,
            },
            canonical,
        ))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum Status {
    Disabled,
    Paused,
    Active,
    Conflict { code: u32 },
    Unavailable { code: Option<u32> },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Trigger {
    pub slot: usize,
    pub revision: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Finish {
    Complete,
    CleanupPending,
    Unconfirmed,
    WorkerUnavailable,
}

pub struct Registration {
    statuses: Slots<Status>,
    #[cfg(windows)]
    worker: Option<native::Worker>,
}

impl Registration {
    pub fn idle(chords: Slots<Option<Chord>>, paused: bool) -> Self {
        Self {
            statuses: idle_statuses(chords, paused),
            #[cfg(windows)]
            worker: None,
        }
    }

    pub fn start(
        chords: Slots<Option<Chord>>,
        revision: u64,
        dispatch: impl Fn(Trigger) + Send + 'static,
    ) -> Self {
        #[cfg(windows)]
        if let Some((worker, statuses)) = native::Worker::start(chords, revision, dispatch) {
            return Self {
                statuses,
                worker: Some(worker),
            };
        }
        #[cfg(not(windows))]
        let _ = (revision, dispatch);
        Self::idle(chords, false)
    }

    pub fn running(&self) -> bool {
        #[cfg(windows)]
        if let Some(worker) = &self.worker {
            return !worker.finished();
        }
        false
    }

    pub fn statuses(&self) -> Slots<Status> {
        #[cfg(windows)]
        if let Some(worker) = &self.worker {
            let current = worker.statuses();
            return if worker.finished() {
                current.map(inactive)
            } else {
                current
            };
        }
        self.statuses.map(inactive)
    }

    pub fn prepare(&mut self, chords: Slots<Option<Chord>>) -> Result<Prepared<'_>, Finish> {
        let statuses = idle_statuses(chords, false);
        #[cfg(windows)]
        let statuses = match &self.worker {
            Some(worker) => match worker.request(native::Command::Prepare(chords))? {
                native::Reply::Prepared(statuses) => statuses,
                _ => return Err(Finish::Unconfirmed),
            },
            None => statuses,
        };
        Ok(Prepared {
            registration: self,
            statuses,
            completed: false,
        })
    }

    fn finish(&mut self, revision: Option<u64>) -> Finish {
        #[cfg(windows)]
        if let Some(worker) = &self.worker {
            let command = revision.map_or(native::Command::Abort, native::Command::Commit);
            return match worker.request(command) {
                Ok(native::Reply::Finished(true)) => Finish::Complete,
                Ok(native::Reply::Finished(false)) => Finish::CleanupPending,
                Ok(_) => Finish::Unconfirmed,
                Err(finish) => finish,
            };
        }
        let _ = revision;
        Finish::Complete
    }
}

pub struct Prepared<'a> {
    registration: &'a mut Registration,
    pub statuses: Slots<Status>,
    completed: bool,
}

impl Prepared<'_> {
    pub fn commit(mut self, revision: u64) -> Finish {
        self.completed = true;
        let finish = self.registration.finish(Some(revision));
        if matches!(finish, Finish::Complete | Finish::CleanupPending) {
            self.registration.statuses = self.statuses;
        }
        finish
    }

    pub fn abort(mut self) -> Finish {
        self.completed = true;
        self.registration.finish(None)
    }
}

impl Drop for Prepared<'_> {
    fn drop(&mut self) {
        if !self.completed {
            let _ = self.registration.finish(None);
        }
    }
}

fn idle_statuses(chords: Slots<Option<Chord>>, paused: bool) -> Slots<Status> {
    chords.map(|chord| match chord {
        None => Status::Disabled,
        Some(_) if paused => Status::Paused,
        Some(_) => Status::Unavailable { code: None },
    })
}

fn inactive(status: Status) -> Status {
    match status {
        Status::Active => Status::Unavailable { code: None },
        status => status,
    }
}

#[cfg(windows)]
mod native {
    use super::{Chord, Finish, SLOT_COUNT, Slots, Status, Trigger, idle_statuses};
    use std::{
        os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
        ptr::{null, null_mut},
        sync::{
            Arc, Mutex,
            atomic::{AtomicBool, Ordering},
            mpsc,
        },
        thread::{self, JoinHandle},
        time::Duration,
    };
    use windows_sys::Win32::{
        Foundation::{
            ERROR_HOTKEY_ALREADY_REGISTERED, ERROR_HOTKEY_NOT_REGISTERED, GetLastError,
            WAIT_OBJECT_0, WAIT_TIMEOUT,
        },
        System::Threading::{CreateEventW, GetCurrentThreadId, INFINITE, SetEvent},
        UI::{
            Input::KeyboardAndMouse::{MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey},
            WindowsAndMessaging::{
                MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_NOREMOVE, PM_REMOVE,
                PeekMessageW, PostThreadMessageW, QS_HOTKEY, QS_POSTMESSAGE, WM_APP, WM_HOTKEY,
                WM_QUIT,
            },
        },
    };

    const FIRST_ID: usize = 0x4150;
    const WAKE: u32 = WM_APP + 1;
    const RESPONSE_LIMIT: Duration = Duration::from_secs(3);
    const SETTLE_POLL_MS: u32 = 50;

    pub(super) enum Command {
        Prepare(Slots<Option<Chord>>),
        Commit(u64),
        Abort,
    }

    pub(super) enum Reply {
        Prepared(Slots<Status>),
        Finished(bool),
        Unconfirmed,
    }

    struct Request {
        command: Command,
        reply: mpsc::SyncSender<Reply>,
        cancelled: Arc<AtomicBool>,
    }

    pub(super) struct Worker {
        stop: Arc<OwnedHandle>,
        thread: Option<JoinHandle<()>>,
        thread_id: u32,
        commands: mpsc::SyncSender<Request>,
        committed: Arc<Mutex<Slots<Status>>>,
        fallback: Arc<AtomicBool>,
    }

    impl Worker {
        pub(super) fn start(
            chords: Slots<Option<Chord>>,
            revision: u64,
            dispatch: impl Fn(Trigger) + Send + 'static,
        ) -> Option<(Self, Slots<Status>)> {
            // The unnamed stop event stays open until the registration owner has joined.
            let raw = unsafe { CreateEventW(null(), 1, 0, null()) };
            if raw.is_null() {
                return None;
            }
            let stop = Arc::new(unsafe { OwnedHandle::from_raw_handle(raw) });
            let worker_stop = Arc::clone(&stop);
            let (ready, started) = mpsc::sync_channel(1);
            let (commands, requests) = mpsc::sync_channel(1);
            let committed = Arc::new(Mutex::new(idle_statuses(chords, false)));
            let worker_committed = Arc::clone(&committed);
            let fallback = Arc::new(AtomicBool::new(false));
            let worker_fallback = Arc::clone(&fallback);
            let thread = thread::Builder::new()
                .name("aitsnap-hotkey".into())
                .spawn(move || {
                    let mut message = MSG::default();
                    // Register and consume messages on this thread and establish its queue before exposing the ID.
                    unsafe { PeekMessageW(&mut message, null_mut(), 0, 0, PM_NOREMOVE) };
                    let mut bindings = NativeBindings::default();
                    let statuses = bindings.prepare(chords);
                    bindings.commit(revision);
                    *worker_committed
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner) = statuses;
                    let mut prepared = None;
                    if ready
                        .send((unsafe { GetCurrentThreadId() }, statuses))
                        .is_err()
                    {
                        return;
                    }
                    let handle = worker_stop.as_raw_handle();
                    loop {
                        // Poll only while a provisional plan needs settlement. A failed wake
                        // cannot leave that plan held indefinitely on a live owner thread.
                        let timeout = if prepared.is_some() {
                            SETTLE_POLL_MS
                        } else {
                            INFINITE
                        };
                        let ready = unsafe {
                            MsgWaitForMultipleObjectsEx(
                                1,
                                &handle,
                                timeout,
                                QS_HOTKEY | QS_POSTMESSAGE,
                                MWMO_INPUTAVAILABLE,
                            )
                        };
                        if ready != WAIT_OBJECT_0 + 1 && ready != WAIT_TIMEOUT {
                            break;
                        }
                        if prepared.is_some()
                            && (ready == WAIT_TIMEOUT
                                || worker_fallback.swap(false, Ordering::AcqRel))
                            && let Ok(request) = requests.try_recv()
                        {
                            service_request(
                                request,
                                &mut bindings.0,
                                &mut prepared,
                                &worker_committed,
                                register,
                                unregister,
                            );
                        }
                        if ready == WAIT_TIMEOUT {
                            continue;
                        }
                        let available =
                            unsafe { PeekMessageW(&mut message, null_mut(), 0, 0, PM_REMOVE) };
                        if available == 0 {
                            continue;
                        }
                        match message.message {
                            WM_QUIT => break,
                            WAKE if message.hwnd.is_null() => {
                                // Only the private mailbox supplies commands.
                                worker_fallback.store(false, Ordering::Release);
                                if let Ok(request) = requests.try_recv() {
                                    service_request(
                                        request,
                                        &mut bindings.0,
                                        &mut prepared,
                                        &worker_committed,
                                        register,
                                        unregister,
                                    );
                                }
                            }
                            WM_HOTKEY if message.hwnd.is_null() => {
                                if let Some(trigger) =
                                    bindings.0.message(message.wParam, message.lParam)
                                {
                                    dispatch(trigger);
                                }
                            }
                            _ => {}
                        }
                    }
                })
                .ok()?;
            let started = started.recv_timeout(RESPONSE_LIMIT);
            let worker = Self {
                stop,
                thread: Some(thread),
                thread_id: started.as_ref().map_or(0, |(id, _)| *id),
                commands,
                committed,
                fallback,
            };
            Some((worker, started.ok()?.1))
        }

        pub(super) fn finished(&self) -> bool {
            self.thread.as_ref().is_some_and(JoinHandle::is_finished)
        }

        pub(super) fn statuses(&self) -> Slots<Status> {
            *self
                .committed
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        }

        pub(super) fn request(&self, command: Command) -> Result<Reply, Finish> {
            submit(
                &self.commands,
                command,
                || {
                    let posted = unsafe { PostThreadMessageW(self.thread_id, WAKE, 0, 0) } != 0;
                    if !posted {
                        self.fallback.store(true, Ordering::Release);
                    }
                    posted
                },
                RESPONSE_LIMIT,
            )
        }
    }

    // A late operation can occupy one mailbox entry without growing the queue.
    fn submit(
        commands: &mpsc::SyncSender<Request>,
        command: Command,
        notify: impl FnOnce() -> bool,
        limit: Duration,
    ) -> Result<Reply, Finish> {
        let (reply, response) = mpsc::sync_channel(0);
        let cancelled = Arc::new(AtomicBool::new(false));
        let request = Request {
            command,
            reply,
            cancelled: Arc::clone(&cancelled),
        };
        match commands.try_send(request) {
            Ok(()) => {}
            Err(mpsc::TrySendError::Full(_)) => {
                notify();
                return Err(Finish::Unconfirmed);
            }
            Err(mpsc::TrySendError::Disconnected(_)) => return Err(Finish::WorkerUnavailable),
        }
        if notify()
            && let Ok(reply) = response.recv_timeout(limit)
        {
            return Ok(reply);
        }
        cancelled.store(true, Ordering::Release);
        Err(Finish::Unconfirmed)
    }

    fn service_request(
        request: Request,
        bindings: &mut Bindings,
        prepared: &mut Option<Slots<Status>>,
        committed: &Mutex<Slots<Status>>,
        mut register: impl FnMut(usize, Chord) -> Status,
        mut unregister: impl FnMut(usize) -> bool,
    ) {
        match request.command {
            Command::Prepare(chords) => {
                if request.cancelled.load(Ordering::Acquire) {
                    return;
                }
                if prepared.is_some() {
                    let _ = request.reply.send(Reply::Unconfirmed);
                    return;
                }
                let statuses = bindings.prepare(chords, &mut register);
                // A candidate remains provisional until the application actually
                // receives its acknowledgement. Abandoning it spares active IDs.
                if request.reply.send(Reply::Prepared(statuses)).is_ok() {
                    *prepared = Some(statuses);
                } else {
                    bindings.abort(&mut unregister);
                }
            }
            Command::Commit(revision) => {
                let Some(statuses) = prepared.take() else {
                    let _ = request.reply.send(Reply::Unconfirmed);
                    return;
                };
                let clean = bindings.commit(revision, &mut unregister);
                *committed
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = statuses;
                let _ = request.reply.send(Reply::Finished(clean));
            }
            Command::Abort => {
                prepared.take();
                // An absent waiter must not cancel settlement of a staged plan.
                let _ = request
                    .reply
                    .send(Reply::Finished(bindings.abort(&mut unregister)));
            }
        }
    }

    impl Drop for Worker {
        fn drop(&mut self) {
            unsafe { SetEvent(self.stop.as_raw_handle()) };
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }

    #[derive(Default)]
    struct NativeBindings(Bindings);

    impl NativeBindings {
        fn prepare(&mut self, chords: Slots<Option<Chord>>) -> Slots<Status> {
            self.0.prepare(chords, register)
        }

        fn commit(&mut self, revision: u64) -> bool {
            self.0.commit(revision, unregister)
        }
    }

    fn register(id: usize, chord: Chord) -> Status {
        let ok = unsafe {
            RegisterHotKey(
                null_mut(),
                id as i32,
                chord.modifiers | MOD_NOREPEAT,
                chord.key,
            )
        };
        if ok == 0 {
            registration_failure(unsafe { GetLastError() })
        } else {
            Status::Active
        }
    }

    impl Drop for NativeBindings {
        fn drop(&mut self) {
            for (slot, chord) in self.0.held.iter().enumerate() {
                if chord.is_some() {
                    unregister(FIRST_ID + slot);
                }
            }
        }
    }

    fn unregister(id: usize) -> bool {
        // This function is only used on the thread that owns these registrations.
        unsafe {
            UnregisterHotKey(null_mut(), id as i32) != 0
                || GetLastError() == ERROR_HOTKEY_NOT_REGISTERED
        }
    }

    // Allow every committed chord and a disjoint full provisional set on the same owner.
    #[derive(Default)]
    struct Bindings {
        held: [Option<Chord>; SLOT_COUNT * 2],
        active: Slots<Option<usize>>,
        prepared: Slots<Option<usize>>,
        revision: u64,
    }

    impl Bindings {
        fn prepare(
            &mut self,
            chords: Slots<Option<Chord>>,
            mut register: impl FnMut(usize, Chord) -> Status,
        ) -> Slots<Status> {
            std::array::from_fn(|slot| {
                self.prepared[slot] = None;
                let Some(chord) = chords[slot] else {
                    return Status::Disabled;
                };
                if let Some(index) = self
                    .held
                    .iter()
                    .position(|existing| *existing == Some(chord))
                {
                    self.prepared[slot] = Some(index);
                    return Status::Active;
                }
                let Some(index) = self.held.iter().position(Option::is_none) else {
                    return Status::Unavailable { code: None };
                };
                let status = register(FIRST_ID + index, chord);
                if status == Status::Active {
                    self.held[index] = Some(chord);
                    self.prepared[slot] = Some(index);
                }
                status
            })
        }

        fn commit(&mut self, revision: u64, unregister: impl FnMut(usize) -> bool) -> bool {
            self.active = self.prepared;
            self.revision = revision;
            self.abort(unregister)
        }

        fn abort(&mut self, mut unregister: impl FnMut(usize) -> bool) -> bool {
            self.prepared = [None; SLOT_COUNT];
            let mut clean = true;
            for (index, held) in self.held.iter_mut().enumerate() {
                if held.is_some() && !self.active.contains(&Some(index)) {
                    if unregister(FIRST_ID + index) {
                        *held = None;
                    } else {
                        clean = false;
                    }
                }
            }
            clean
        }

        fn message(&self, id: usize, key_data: isize) -> Option<Trigger> {
            let index = id.checked_sub(FIRST_ID)?;
            let chord = self.held.get(index).copied().flatten()?;
            let data = key_data as u32;
            let modifiers = data & 0xffff & !MOD_NOREPEAT;
            if modifiers != chord.modifiers || data >> 16 != chord.key {
                return None;
            }
            let slot = self
                .active
                .iter()
                .position(|current| *current == Some(index))?;
            Some(Trigger {
                slot,
                revision: self.revision,
            })
        }
    }

    fn registration_failure(code: u32) -> Status {
        if code == ERROR_HOTKEY_ALREADY_REGISTERED {
            Status::Conflict { code }
        } else {
            Status::Unavailable { code: Some(code) }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::hotkey::fixture_slots;

        #[test]
        fn all_eight_replacements_fit_without_releasing_committed_routes() {
            let mut bindings = Bindings::default();
            let first: Slots<_> = std::array::from_fn(|slot| {
                Some(Chord::parse(&format!("Ctrl+Alt+F{}", 13 + slot)).unwrap().0)
            });
            let next: Slots<_> = std::array::from_fn(|slot| {
                Some(
                    Chord::parse(&format!("Ctrl+Shift+F{}", 13 + slot))
                        .unwrap()
                        .0,
                )
            });
            assert_eq!(
                bindings.prepare(first, |_, _| Status::Active),
                [Status::Active; SLOT_COUNT]
            );
            assert!(bindings.commit(11, |_| panic!("initial slots should remain registered")));
            let mut assigned = Vec::new();
            let staged = bindings.prepare(next, |id, _| {
                assigned.push(id);
                if id == FIRST_ID + SLOT_COUNT * 2 - 1 {
                    Status::Conflict { code: 1409 }
                } else {
                    Status::Active
                }
            });
            assert_eq!(
                assigned,
                (FIRST_ID + SLOT_COUNT..FIRST_ID + SLOT_COUNT * 2).collect::<Vec<_>>()
            );
            assert_eq!(staged[SLOT_COUNT - 1], Status::Conflict { code: 1409 });
            assert_eq!(
                bindings.message(
                    FIRST_ID + SLOT_COUNT - 1,
                    chord_data(first[SLOT_COUNT - 1].unwrap())
                ),
                Some(Trigger {
                    slot: SLOT_COUNT - 1,
                    revision: 11
                })
            );
            let mut removed = Vec::new();
            assert!(bindings.abort(|id| {
                removed.push(id);
                true
            }));
            assert_eq!(removed, assigned[..SLOT_COUNT - 1]);
            assert_eq!(
                bindings.prepare(next, |_, _| Status::Active),
                [Status::Active; SLOT_COUNT]
            );
            assert!(bindings.commit(12, |_| true));
            assert_eq!(
                bindings.message(
                    FIRST_ID + SLOT_COUNT * 2 - 1,
                    chord_data(next[SLOT_COUNT - 1].unwrap())
                ),
                Some(Trigger {
                    slot: SLOT_COUNT - 1,
                    revision: 12
                })
            );
            assert!(
                bindings
                    .message(FIRST_ID, chord_data(first[0].unwrap()))
                    .is_none()
            );
        }

        #[test]
        fn dispatch_checks_registered_id_and_exact_chord() {
            let primary = chord("Ctrl+Shift+F8");
            let alternate = chord("Ctrl+Alt+F9");
            let mut bindings = Bindings::default();
            assert_eq!(
                bindings.prepare(
                    fixture_slots([Some(primary), Some(alternate)], None),
                    |_, _| Status::Active
                ),
                fixture_slots([Status::Active, Status::Active], Status::Disabled)
            );
            assert!(bindings.commit(4, |_| true));
            assert_eq!(
                bindings.message(FIRST_ID, chord_data(primary)),
                Some(Trigger {
                    slot: 0,
                    revision: 4
                })
            );
            assert_eq!(
                bindings.message(FIRST_ID + 1, chord_data(alternate)),
                Some(Trigger {
                    slot: 1,
                    revision: 4
                })
            );
            assert!(
                bindings
                    .message(FIRST_ID + 1, chord_data(primary))
                    .is_none()
            );
            assert!(
                bindings
                    .message(FIRST_ID - 1, chord_data(primary))
                    .is_none()
            );
            assert!(
                bindings
                    .message(FIRST_ID + 2, chord_data(primary))
                    .is_none()
            );
        }

        #[test]
        fn candidate_conflict_or_persistence_abort_keeps_existing_ids_and_dispatch() {
            let first = chord("Ctrl+Shift+F8");
            let second = chord("Ctrl+Shift+F9");
            let added = chord("Ctrl+Shift+F10");
            let conflict = chord("Ctrl+Shift+F11");
            let mut bindings = Bindings::default();
            bindings.prepare(fixture_slots([Some(first), Some(second)], None), |_, _| {
                Status::Active
            });
            assert!(bindings.commit(7, |_| unreachable!()));

            let denied = Status::Conflict {
                code: ERROR_HOTKEY_ALREADY_REGISTERED,
            };
            let simulated = bindings.prepare(
                fixture_slots([Some(added), Some(conflict)], None),
                |_, chord| {
                    if chord == conflict {
                        denied
                    } else {
                        Status::Active
                    }
                },
            );
            assert_eq!(
                simulated,
                fixture_slots([Status::Active, denied], Status::Disabled)
            );
            assert!(bindings.message(FIRST_ID + 2, chord_data(added)).is_none());
            let mut released = Vec::new();
            assert!(bindings.abort(|id| {
                released.push(id);
                true
            }));
            assert_eq!(released, [FIRST_ID + 2]);
            assert_eq!(
                bindings.message(FIRST_ID, chord_data(first)),
                Some(Trigger {
                    slot: 0,
                    revision: 7
                })
            );
            assert_eq!(
                bindings.message(FIRST_ID + 1, chord_data(second)),
                Some(Trigger {
                    slot: 1,
                    revision: 7
                })
            );

            assert_eq!(
                bindings.prepare(fixture_slots([Some(added), None], None), |_, _| {
                    Status::Active
                }),
                fixture_slots([Status::Active, Status::Disabled], Status::Disabled)
            );
            // Durable publication failure takes the same abort path.
            released.clear();
            assert!(bindings.abort(|id| {
                released.push(id);
                true
            }));
            assert_eq!(released, [FIRST_ID + 2]);
            assert!(bindings.message(FIRST_ID, chord_data(first)).is_some());
            assert!(bindings.message(FIRST_ID + 1, chord_data(second)).is_some());
        }

        #[test]
        fn action_revision_tags_queued_press_and_slot_swaps_reuse_original_ids() {
            let first = chord("Ctrl+Shift+F8");
            let second = chord("Ctrl+Shift+F9");
            let mut bindings = Bindings::default();
            bindings.prepare(fixture_slots([Some(first), Some(second)], None), |_, _| {
                Status::Active
            });
            assert!(bindings.commit(11, |_| unreachable!()));
            let previously_queued = bindings.message(FIRST_ID, chord_data(first)).unwrap();

            // A meaning-only update holds all native registrations.
            bindings.prepare(
                fixture_slots([Some(first), Some(second)], None),
                |_, _| unreachable!(),
            );
            assert!(bindings.commit(12, |_| unreachable!()));
            assert_eq!(
                previously_queued,
                Trigger {
                    slot: 0,
                    revision: 11
                }
            );
            assert_eq!(
                bindings.message(FIRST_ID, chord_data(first)),
                Some(Trigger {
                    slot: 0,
                    revision: 12
                })
            );

            bindings.prepare(
                fixture_slots([Some(second), Some(first)], None),
                |_, _| unreachable!(),
            );
            assert!(bindings.commit(13, |_| unreachable!()));
            assert_eq!(
                bindings.message(FIRST_ID, chord_data(first)),
                Some(Trigger {
                    slot: 1,
                    revision: 13
                })
            );
        }

        #[test]
        fn failed_provisional_cleanup_is_reported_without_releasing_an_active_id() {
            let first = chord("Ctrl+Shift+F8");
            let provisional = chord("Ctrl+Shift+F9");
            let mut bindings = Bindings::default();
            bindings.prepare(fixture_slots([Some(first), None], None), |_, _| {
                Status::Active
            });
            bindings.commit(1, |_| unreachable!());
            bindings.prepare(fixture_slots([Some(provisional), None], None), |_, _| {
                Status::Active
            });
            assert!(!bindings.abort(|id| {
                assert_eq!(id, FIRST_ID + 1);
                false
            }));
            assert!(
                bindings
                    .message(FIRST_ID + 1, chord_data(provisional))
                    .is_none()
            );
            assert_eq!(
                bindings.message(FIRST_ID, chord_data(first)),
                Some(Trigger {
                    slot: 0,
                    revision: 1
                })
            );
        }

        #[test]
        fn failed_wake_and_timeout_leave_active_bindings_and_bound_the_mailbox() {
            let current = chord("Ctrl+Shift+F8");
            let candidate = chord("Ctrl+Shift+F9");
            let mut bindings = Bindings::default();
            let reported = bindings.prepare(fixture_slots([Some(current), None], None), |_, _| {
                Status::Active
            });
            assert!(bindings.commit(1, |_| unreachable!()));
            let reported = Mutex::new(reported);
            let mut prepared = None;
            let (send, receive) = mpsc::sync_channel(1);

            for posted in [false, true] {
                let result = submit(
                    &send,
                    Command::Prepare(fixture_slots([Some(candidate), None], None)),
                    || posted,
                    Duration::ZERO,
                );
                assert!(matches!(result, Err(Finish::Unconfirmed)));
                let mut retry_woke = false;
                let retry = submit(
                    &send,
                    Command::Prepare(fixture_slots([Some(candidate), None], None)),
                    || {
                        retry_woke = true;
                        true
                    },
                    Duration::ZERO,
                );
                assert!(matches!(retry, Err(Finish::Unconfirmed)));
                assert!(retry_woke);
                let abandoned = receive.try_recv().unwrap();
                service_request(
                    abandoned,
                    &mut bindings,
                    &mut prepared,
                    &reported,
                    |_, _| panic!("abandoned request must not register"),
                    |_| panic!("active binding must not be released"),
                );
                assert!(receive.try_recv().is_err());
                assert!(prepared.is_none());
                assert_eq!(
                    bindings.message(FIRST_ID, chord_data(current)),
                    Some(Trigger {
                        slot: 0,
                        revision: 1
                    })
                );
            }
        }

        #[test]
        fn owner_releases_only_provisional_ids_if_prepared_reply_loses_its_waiter() {
            let current = chord("Ctrl+Shift+F8");
            let candidate = chord("Ctrl+Shift+F9");
            let mut bindings = Bindings::default();
            let reported = bindings.prepare(fixture_slots([Some(current), None], None), |_, _| {
                Status::Active
            });
            assert!(bindings.commit(1, |_| unreachable!()));
            let reported = Mutex::new(reported);
            let mut prepared = None;
            let (reply, response) = mpsc::sync_channel(0);
            drop(response);
            let performed = Request {
                command: Command::Prepare(fixture_slots([Some(candidate), None], None)),
                reply,
                cancelled: Arc::new(AtomicBool::new(false)),
            };
            let mut released = Vec::new();
            service_request(
                performed,
                &mut bindings,
                &mut prepared,
                &reported,
                |_, _| Status::Active,
                |id| {
                    released.push(id);
                    true
                },
            );
            assert!(prepared.is_none());
            assert_eq!(released, [FIRST_ID + 1]);
            assert_eq!(
                bindings.message(FIRST_ID, chord_data(current)),
                Some(Trigger {
                    slot: 0,
                    revision: 1
                })
            );
        }

        #[test]
        fn deferred_abort_and_durable_commit_settle_without_destroying_the_owner() {
            let current = chord("Ctrl+Shift+F8");
            let candidate = chord("Ctrl+Shift+F9");
            let mut bindings = Bindings::default();
            let old_statuses = bindings
                .prepare(fixture_slots([Some(current), None], None), |_, _| {
                    Status::Active
                });
            assert!(bindings.commit(1, |_| unreachable!()));
            let reported = Mutex::new(old_statuses);
            let (send, receive) = mpsc::sync_channel(1);

            let mut prepared = Some(
                bindings.prepare(fixture_slots([None, Some(candidate)], None), |_, _| {
                    Status::Active
                }),
            );
            assert!(matches!(
                submit(&send, Command::Abort, || false, Duration::ZERO),
                Err(Finish::Unconfirmed)
            ));
            assert_eq!(*reported.lock().unwrap(), old_statuses);
            let mut released = Vec::new();
            service_request(
                receive.try_recv().unwrap(),
                &mut bindings,
                &mut prepared,
                &reported,
                |_, _| unreachable!(),
                |id| {
                    released.push(id);
                    true
                },
            );
            assert_eq!(released, [FIRST_ID + 1]);
            assert_eq!(
                bindings.message(FIRST_ID, chord_data(current)),
                Some(Trigger {
                    slot: 0,
                    revision: 1
                })
            );

            prepared = Some(
                bindings.prepare(fixture_slots([None, Some(candidate)], None), |_, _| {
                    Status::Active
                }),
            );
            assert!(matches!(
                submit(&send, Command::Commit(2), || false, Duration::ZERO),
                Err(Finish::Unconfirmed)
            ));
            assert_eq!(*reported.lock().unwrap(), old_statuses);
            released.clear();
            service_request(
                receive.try_recv().unwrap(),
                &mut bindings,
                &mut prepared,
                &reported,
                |_, _| unreachable!(),
                |id| {
                    released.push(id);
                    true
                },
            );
            assert_eq!(released, [FIRST_ID]);
            assert_eq!(
                *reported.lock().unwrap(),
                fixture_slots([Status::Disabled, Status::Active], Status::Disabled)
            );
            assert_eq!(
                bindings.message(FIRST_ID + 1, chord_data(candidate)),
                Some(Trigger {
                    slot: 1,
                    revision: 2
                })
            );
        }

        fn chord(text: &str) -> Chord {
            Chord::parse(text).unwrap().0
        }

        fn chord_data(chord: Chord) -> isize {
            ((chord.key << 16) | chord.modifiers) as isize
        }

        const CHILD_MODE: &str = "AITSNAP_TEST_HOTKEY_CHILD";
        const CONFLICT_READY: &str = "AITSNAP_OWNED_HOTKEY_CONFLICT_READY";
        const TEST_NAME: &str = "hotkey::native::tests::owned_win32_queue_conflict_and_release";

        struct ChildGuard(std::process::Child);

        impl Drop for ChildGuard {
            fn drop(&mut self) {
                if !matches!(self.0.try_wait(), Ok(Some(_))) {
                    let _ = self.0.kill();
                    let _ = self.0.wait();
                }
            }
        }

        #[test]
        #[ignore = "explicit separate scheduling for one temporary task-owned global chord"]
        fn owned_win32_queue_conflict_and_release() {
            use std::{
                io::{BufRead, BufReader, Write},
                os::windows::process::CommandExt,
                process::{self, Command as ChildCommand, Stdio},
                time::Instant,
            };
            use windows_sys::Win32::{
                System::Threading::CREATE_NO_WINDOW, UI::WindowsAndMessaging::PostThreadMessageW,
            };

            let chord = Chord::parse("Ctrl+Alt+Shift+F22").unwrap().0;
            let requested = fixture_slots([Some(chord), None], None);
            if std::env::var_os(CHILD_MODE).is_some() {
                let (probe, conflict) = Worker::start(requested, 1, |_| {}).unwrap();
                assert_eq!(
                    conflict,
                    fixture_slots(
                        [
                            Status::Conflict {
                                code: ERROR_HOTKEY_ALREADY_REGISTERED
                            },
                            Status::Disabled,
                        ],
                        Status::Disabled
                    )
                );
                drop(probe);
                println!(
                    "{CONFLICT_READY} pid={} Win32={}",
                    process::id(),
                    ERROR_HOTKEY_ALREADY_REGISTERED
                );
                std::io::stdout().flush().unwrap();

                let mut command = String::new();
                std::io::stdin().read_line(&mut command).unwrap();
                assert_eq!(command.trim(), "released");
                let (rebound, statuses) = Worker::start(requested, 1, |_| {}).unwrap();
                assert_eq!(
                    statuses,
                    fixture_slots([Status::Active, Status::Disabled], Status::Disabled)
                );
                println!(
                    "post-release registration pid={} thread={}",
                    process::id(),
                    rebound.thread_id
                );
                drop(rebound);
                println!("child joined native worker");
                return;
            }

            let (sink, dispatches) = mpsc::channel();
            let (owner, statuses) = Worker::start(requested, 1, move |trigger| {
                let _ = sink.send(trigger);
            })
            .unwrap();
            assert_eq!(
                statuses,
                fixture_slots([Status::Active, Status::Disabled], Status::Disabled),
                "fixture chord unavailable, aborting without disturbing the registered owner"
            );
            eprintln!(
                "owner pid={} thread={} chord=Ctrl+Alt+Shift+F22",
                process::id(),
                owner.thread_id
            );

            // Post only to our known worker queue; no keyboard input is synthesized.
            let data = ((chord.key << 16) | chord.modifiers) as isize;
            let posted = unsafe { PostThreadMessageW(owner.thread_id, WM_HOTKEY, FIRST_ID, data) };
            assert_ne!(posted, 0);
            assert_eq!(
                dispatches.recv_timeout(Duration::from_secs(3)).unwrap(),
                Trigger {
                    slot: 0,
                    revision: 1
                }
            );
            eprintln!("owned WM_HOTKEY dispatch acknowledged");

            let mut child = ChildGuard(
                ChildCommand::new(std::env::current_exe().unwrap())
                    .args([
                        "--exact",
                        TEST_NAME,
                        "--ignored",
                        "--nocapture",
                        "--test-threads=1",
                    ])
                    .env(CHILD_MODE, "1")
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .creation_flags(CREATE_NO_WINDOW)
                    .spawn()
                    .unwrap(),
            );
            let stdout = child.0.stdout.take().unwrap();
            let (ready, acknowledged) = mpsc::channel();
            let reader = thread::spawn(move || {
                for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                    eprintln!("probe: {line}");
                    if line.contains(CONFLICT_READY) {
                        let _ = ready.send(());
                    }
                }
            });
            acknowledged.recv_timeout(Duration::from_secs(8)).unwrap();
            let alternate = fixture_slots([None, Some(chord)], None);
            assert!(matches!(
                owner.request(Command::Prepare(alternate)),
                Ok(Reply::Prepared(states)) if states[0] == Status::Disabled
                    && states[1] == Status::Active && states[2..].iter().all(|state| *state == Status::Disabled)
            ));
            assert!(matches!(
                owner.request(Command::Abort),
                Ok(Reply::Finished(true))
            ));
            assert_ne!(
                unsafe { PostThreadMessageW(owner.thread_id, WM_HOTKEY, FIRST_ID, data) },
                0
            );
            assert_eq!(
                dispatches.recv_timeout(Duration::from_secs(3)).unwrap(),
                Trigger {
                    slot: 0,
                    revision: 1
                }
            );
            assert!(matches!(
                owner.request(Command::Prepare(alternate)),
                Ok(Reply::Prepared(states)) if states[0] == Status::Disabled
                    && states[1] == Status::Active && states[2..].iter().all(|state| *state == Status::Disabled)
            ));
            assert!(matches!(
                owner.request(Command::Commit(2)),
                Ok(Reply::Finished(true))
            ));
            assert_ne!(
                unsafe { PostThreadMessageW(owner.thread_id, WM_HOTKEY, FIRST_ID, data) },
                0
            );
            assert_eq!(
                dispatches.recv_timeout(Duration::from_secs(3)).unwrap(),
                Trigger {
                    slot: 1,
                    revision: 2
                }
            );
            eprintln!(
                "same-owner abort preserved the first route; commit retained the chord on the alternate route"
            );
            drop(owner);
            eprintln!("owner joined native worker");
            writeln!(child.0.stdin.take().unwrap(), "released").unwrap();

            let deadline = Instant::now() + Duration::from_secs(8);
            let exit = loop {
                if let Some(status) = child.0.try_wait().unwrap() {
                    break status;
                }
                assert!(Instant::now() < deadline, "owned probe did not exit");
                thread::sleep(Duration::from_millis(20));
            };
            reader.join().unwrap();
            eprintln!("probe exit={exit}");
            assert!(exit.success());
        }

        #[test]
        fn os_conflict_is_distinct_from_other_failures() {
            let code = ERROR_HOTKEY_ALREADY_REGISTERED;
            assert_eq!(registration_failure(code), Status::Conflict { code });
            assert_eq!(
                registration_failure(5),
                Status::Unavailable { code: Some(5) }
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parser_canonicalizes_the_same_chord_for_duplicate_detection() {
        let canonical = Chord::parse("Ctrl+Alt+Shift+F8").unwrap();
        assert_eq!(
            Chord::parse(" shift + alt + ctrl + f8 ").unwrap(),
            canonical
        );
        assert_eq!(Chord::parse("Alt+Space").unwrap().1, "Alt+Space");
    }

    #[test]
    fn parser_rejects_reserved_typing_and_malformed_chords() {
        for bad in [
            "Ctrl+F12",
            "Shift+A",
            "A",
            "Ctrl+Ctrl+A",
            "Ctrl++A",
            "Ctrl+F08",
            "Alt+F25",
        ] {
            assert!(Chord::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn paused_slots_and_disabled_slots_do_not_report_registration() {
        let chord = Chord::parse("Ctrl+Alt+F9").unwrap().0;
        assert_eq!(
            Registration::idle(fixture_slots([None, Some(chord)], None), true).statuses(),
            fixture_slots([Status::Disabled, Status::Paused], Status::Disabled),
        );
    }
}
