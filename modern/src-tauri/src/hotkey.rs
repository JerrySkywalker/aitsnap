// SPDX-License-Identifier: Apache-2.0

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
    WorkerUnavailable,
}

pub struct Registration {
    statuses: [Status; 2],
    #[cfg(windows)]
    worker: Option<native::Worker>,
}

impl Registration {
    pub fn idle(chords: [Option<Chord>; 2], paused: bool) -> Self {
        Self {
            statuses: idle_statuses(chords, paused),
            #[cfg(windows)]
            worker: None,
        }
    }

    pub fn start(
        chords: [Option<Chord>; 2],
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

    pub fn statuses(&self) -> [Status; 2] {
        if self.running() {
            self.statuses
        } else {
            self.statuses.map(inactive)
        }
    }

    pub fn prepare(&mut self, chords: [Option<Chord>; 2]) -> Result<Prepared<'_>, Finish> {
        let statuses = idle_statuses(chords, false);
        #[cfg(windows)]
        let statuses = match &self.worker {
            Some(worker) => match worker.request(native::Command::Prepare(chords)) {
                Some(native::Reply::Prepared(statuses)) => statuses,
                _ => {
                    self.worker.take();
                    return Err(Finish::WorkerUnavailable);
                }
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
            match worker.request(command) {
                Some(native::Reply::Finished(true)) => return Finish::Complete,
                Some(native::Reply::Finished(false)) => return Finish::CleanupPending,
                _ => {
                    self.worker.take();
                    return Finish::WorkerUnavailable;
                }
            }
        }
        let _ = revision;
        Finish::Complete
    }
}

pub struct Prepared<'a> {
    registration: &'a mut Registration,
    pub statuses: [Status; 2],
    completed: bool,
}

impl Prepared<'_> {
    pub fn commit(mut self, revision: u64) -> Finish {
        self.completed = true;
        let finish = self.registration.finish(Some(revision));
        self.registration.statuses = self.statuses;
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

fn idle_statuses(chords: [Option<Chord>; 2], paused: bool) -> [Status; 2] {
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
    use super::{Chord, Status, Trigger};
    use std::{
        os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
        ptr::{null, null_mut},
        sync::{Arc, mpsc},
        thread::{self, JoinHandle},
        time::Duration,
    };
    use windows_sys::Win32::{
        Foundation::{
            ERROR_HOTKEY_ALREADY_REGISTERED, ERROR_HOTKEY_NOT_REGISTERED, GetLastError,
            WAIT_OBJECT_0,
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

    pub(super) enum Command {
        Prepare([Option<Chord>; 2]),
        Commit(u64),
        Abort,
    }

    pub(super) enum Reply {
        Prepared([Status; 2]),
        Finished(bool),
    }

    struct Request {
        command: Command,
        reply: mpsc::SyncSender<Reply>,
    }

    pub(super) struct Worker {
        stop: Arc<OwnedHandle>,
        thread: Option<JoinHandle<()>>,
        thread_id: u32,
        commands: mpsc::Sender<Request>,
    }

    impl Worker {
        pub(super) fn start(
            chords: [Option<Chord>; 2],
            revision: u64,
            dispatch: impl Fn(Trigger) + Send + 'static,
        ) -> Option<(Self, [Status; 2])> {
            // The unnamed stop event stays open until the registration owner has joined.
            let raw = unsafe { CreateEventW(null(), 1, 0, null()) };
            if raw.is_null() {
                return None;
            }
            let stop = Arc::new(unsafe { OwnedHandle::from_raw_handle(raw) });
            let worker_stop = Arc::clone(&stop);
            let (ready, started) = mpsc::sync_channel(1);
            let (commands, requests) = mpsc::channel::<Request>();
            let thread = thread::Builder::new()
                .name("aitsnap-hotkey".into())
                .spawn(move || {
                    let mut message = MSG::default();
                    // Register and consume messages on this thread and establish its queue before exposing the ID.
                    unsafe { PeekMessageW(&mut message, null_mut(), 0, 0, PM_NOREMOVE) };
                    let mut bindings = NativeBindings::default();
                    let statuses = bindings.prepare(chords);
                    bindings.commit(revision);
                    if ready
                        .send((unsafe { GetCurrentThreadId() }, statuses))
                        .is_err()
                    {
                        return;
                    }
                    let handle = worker_stop.as_raw_handle();
                    loop {
                        let ready = unsafe {
                            MsgWaitForMultipleObjectsEx(
                                1,
                                &handle,
                                INFINITE,
                                QS_HOTKEY | QS_POSTMESSAGE,
                                MWMO_INPUTAVAILABLE,
                            )
                        };
                        if ready != WAIT_OBJECT_0 + 1 {
                            break;
                        }
                        let available =
                            unsafe { PeekMessageW(&mut message, null_mut(), 0, 0, PM_REMOVE) };
                        if available == 0 {
                            continue;
                        }
                        match message.message {
                            WM_QUIT => break,
                            WAKE if message.hwnd.is_null() => {
                                // The queue marker carries no trusted data. Only the private Rust channel supplies commands.
                                if let Ok(request) = requests.try_recv() {
                                    let reply = match request.command {
                                        Command::Prepare(chords) => {
                                            Reply::Prepared(bindings.prepare(chords))
                                        }
                                        Command::Commit(revision) => {
                                            Reply::Finished(bindings.commit(revision))
                                        }
                                        Command::Abort => Reply::Finished(bindings.abort()),
                                    };
                                    let _ = request.reply.send(reply);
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
            };
            Some((worker, started.ok()?.1))
        }

        pub(super) fn finished(&self) -> bool {
            self.thread.as_ref().is_some_and(JoinHandle::is_finished)
        }

        pub(super) fn request(&self, command: Command) -> Option<Reply> {
            let (reply, response) = mpsc::sync_channel(1);
            self.commands.send(Request { command, reply }).ok()?;
            // WM_HOTKEY is read in queue order and tagged with the current action revision before dispatch.
            if unsafe { PostThreadMessageW(self.thread_id, WAKE, 0, 0) } == 0 {
                return None;
            }
            response.recv_timeout(RESPONSE_LIMIT).ok()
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
        fn prepare(&mut self, chords: [Option<Chord>; 2]) -> [Status; 2] {
            self.0.prepare(chords, |id, chord| {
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
            })
        }

        fn commit(&mut self, revision: u64) -> bool {
            self.0.commit(revision, unregister)
        }

        fn abort(&mut self) -> bool {
            self.0.abort(unregister)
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

    // Four IDs allow two old chords and two distinct provisional chords to coexist.
    #[derive(Default)]
    struct Bindings {
        held: [Option<Chord>; 4],
        active: [Option<usize>; 2],
        prepared: [Option<usize>; 2],
        revision: u64,
    }

    impl Bindings {
        fn prepare(
            &mut self,
            chords: [Option<Chord>; 2],
            mut register: impl FnMut(usize, Chord) -> Status,
        ) -> [Status; 2] {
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
            self.prepared = [None; 2];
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

        #[test]
        fn dispatch_checks_registered_id_and_exact_chord() {
            let primary = chord("Ctrl+Shift+F8");
            let alternate = chord("Ctrl+Alt+F9");
            let mut bindings = Bindings::default();
            assert_eq!(
                bindings.prepare([Some(primary), Some(alternate)], |_, _| Status::Active),
                [Status::Active; 2]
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
            bindings.prepare([Some(first), Some(second)], |_, _| Status::Active);
            assert!(bindings.commit(7, |_| unreachable!()));

            let denied = Status::Conflict {
                code: ERROR_HOTKEY_ALREADY_REGISTERED,
            };
            let simulated = bindings.prepare([Some(added), Some(conflict)], |_, chord| {
                if chord == conflict {
                    denied
                } else {
                    Status::Active
                }
            });
            assert_eq!(simulated, [Status::Active, denied]);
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
                bindings.prepare([Some(added), None], |_, _| Status::Active),
                [Status::Active, Status::Disabled]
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
            bindings.prepare([Some(first), Some(second)], |_, _| Status::Active);
            assert!(bindings.commit(11, |_| unreachable!()));
            let previously_queued = bindings.message(FIRST_ID, chord_data(first)).unwrap();

            // A meaning-only update holds all native registrations.
            bindings.prepare([Some(first), Some(second)], |_, _| unreachable!());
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

            bindings.prepare([Some(second), Some(first)], |_, _| unreachable!());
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
            bindings.prepare([Some(first), None], |_, _| Status::Active);
            bindings.commit(1, |_| unreachable!());
            bindings.prepare([Some(provisional), None], |_, _| Status::Active);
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
            let requested = [Some(chord), None];
            if std::env::var_os(CHILD_MODE).is_some() {
                let (probe, conflict) = Worker::start(requested, 1, |_| {}).unwrap();
                assert_eq!(
                    conflict,
                    [
                        Status::Conflict {
                            code: ERROR_HOTKEY_ALREADY_REGISTERED
                        },
                        Status::Disabled,
                    ]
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
                assert_eq!(statuses, [Status::Active, Status::Disabled]);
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
                [Status::Active, Status::Disabled],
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
            let alternate = [None, Some(chord)];
            assert!(matches!(
                owner.request(Command::Prepare(alternate)),
                Some(Reply::Prepared([Status::Disabled, Status::Active]))
            ));
            assert!(matches!(
                owner.request(Command::Abort),
                Some(Reply::Finished(true))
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
                Some(Reply::Prepared([Status::Disabled, Status::Active]))
            ));
            assert!(matches!(
                owner.request(Command::Commit(2)),
                Some(Reply::Finished(true))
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
            Registration::idle([None, Some(chord)], true).statuses(),
            [Status::Disabled, Status::Paused],
        );
    }
}
