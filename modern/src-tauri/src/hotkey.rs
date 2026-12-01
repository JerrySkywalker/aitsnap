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

pub struct Registration {
    statuses: [Status; 2],
    #[cfg(windows)]
    worker: Option<native::Worker>,
}

impl Registration {
    pub fn idle(chords: [Option<Chord>; 2], paused: bool) -> Self {
        Self {
            statuses: chords.map(|chord| match chord {
                None => Status::Disabled,
                Some(_) if paused => Status::Paused,
                Some(_) => Status::Unavailable { code: None },
            }),
            #[cfg(windows)]
            worker: None,
        }
    }

    pub fn start(chords: [Option<Chord>; 2], dispatch: impl Fn(usize) + Send + 'static) -> Self {
        let registration = Self::idle(chords, false);
        if chords.iter().all(Option::is_none) {
            return registration;
        }
        #[cfg(windows)]
        if let Some((worker, statuses)) = native::Worker::start(chords, dispatch) {
            return Self {
                statuses,
                worker: Some(worker),
            };
        }
        #[cfg(not(windows))]
        let _ = dispatch;
        registration
    }

    pub fn statuses(&self) -> [Status; 2] {
        #[cfg(windows)]
        if self.worker.as_ref().is_some_and(native::Worker::finished) {
            return self.statuses.map(|status| match status {
                Status::Active => Status::Unavailable { code: None },
                status => status,
            });
        }
        self.statuses
    }
}

#[cfg(windows)]
mod native {
    use super::{Chord, Status};
    use std::{
        os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
        ptr::{null, null_mut},
        sync::{Arc, mpsc},
        thread::{self, JoinHandle},
        time::Duration,
    };
    use windows_sys::Win32::{
        Foundation::{ERROR_HOTKEY_ALREADY_REGISTERED, GetLastError, WAIT_OBJECT_0},
        System::Threading::{CreateEventW, INFINITE, SetEvent},
        UI::{
            Input::KeyboardAndMouse::{MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey},
            WindowsAndMessaging::{
                MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_NOREMOVE, PM_REMOVE,
                PeekMessageW, QS_HOTKEY, QS_POSTMESSAGE, WM_HOTKEY, WM_QUIT,
            },
        },
    };

    #[cfg(test)]
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;

    const FIRST_ID: usize = 0x4150;

    struct Ready {
        statuses: [Status; 2],
        #[cfg(test)]
        thread_id: u32,
    }

    pub(super) struct Worker {
        stop: Arc<OwnedHandle>,
        thread: Option<JoinHandle<()>>,
        #[cfg(test)]
        thread_id: u32,
    }

    impl Worker {
        pub(super) fn start(
            chords: [Option<Chord>; 2],
            dispatch: impl Fn(usize) + Send + 'static,
        ) -> Option<(Self, [Status; 2])> {
            // An unnamed manual-reset event belongs only to this registration.
            let raw = unsafe { CreateEventW(null(), 1, 0, null()) };
            if raw.is_null() {
                return None;
            }
            let stop = Arc::new(unsafe { OwnedHandle::from_raw_handle(raw) });
            let worker_stop = Arc::clone(&stop);
            let (sender, receiver) = mpsc::sync_channel(1);
            let thread = thread::Builder::new()
                .name("aitsnap-hotkey".into())
                .spawn(move || {
                    let mut message = MSG::default();
                    // Establish this owning thread's queue before advertising registrations.
                    unsafe { PeekMessageW(&mut message, null_mut(), 0, 0, PM_NOREMOVE) };
                    let mut bindings = Bindings([None; 2]);
                    let statuses = std::array::from_fn(|slot| {
                        chords[slot]
                            .map_or(Status::Disabled, |chord| bindings.register(slot, chord))
                    });
                    let ready = Ready {
                        statuses,
                        #[cfg(test)]
                        thread_id: unsafe { GetCurrentThreadId() },
                    };
                    if sender.send(ready).is_err() || !statuses.contains(&Status::Active) {
                        return;
                    }
                    let handle = worker_stop.as_raw_handle();
                    loop {
                        // The owned event has priority over pending messages on deletion.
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
                        if available != 0 && message.message == WM_QUIT {
                            break;
                        }
                        if available != 0
                            && let Some(slot) = matching_slot(
                                bindings.0,
                                message.hwnd.is_null(),
                                message.message,
                                message.wParam,
                                message.lParam,
                            )
                        {
                            dispatch(slot);
                        }
                    }
                })
                .ok()?;
            let ready = receiver.recv_timeout(Duration::from_secs(3));
            let worker = Self {
                stop,
                thread: Some(thread),
                #[cfg(test)]
                thread_id: ready.as_ref().map_or(0, |record| record.thread_id),
            };
            Some((worker, ready.ok()?.statuses))
        }

        pub(super) fn finished(&self) -> bool {
            self.thread.as_ref().is_some_and(JoinHandle::is_finished)
        }
    }

    impl Drop for Worker {
        fn drop(&mut self) {
            // The handle remains open through the join and cannot be replaced by a thread ID.
            unsafe { SetEvent(self.stop.as_raw_handle()) };
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }

    struct Bindings([Option<Chord>; 2]);

    impl Bindings {
        fn register(&mut self, slot: usize, chord: Chord) -> Status {
            let ok = unsafe {
                RegisterHotKey(
                    null_mut(),
                    (FIRST_ID + slot) as i32,
                    chord.modifiers | MOD_NOREPEAT,
                    chord.key,
                )
            };
            if ok == 0 {
                return registration_failure(unsafe { GetLastError() });
            }
            self.0[slot] = Some(chord);
            Status::Active
        }
    }

    impl Drop for Bindings {
        fn drop(&mut self) {
            for (slot, chord) in self.0.iter().enumerate() {
                if chord.is_some() {
                    // A thread registration must be unregistered by the owning thread.
                    unsafe { UnregisterHotKey(null_mut(), (FIRST_ID + slot) as i32) };
                }
            }
        }
    }

    fn registration_failure(code: u32) -> Status {
        if code == ERROR_HOTKEY_ALREADY_REGISTERED {
            Status::Conflict { code }
        } else {
            Status::Unavailable { code: Some(code) }
        }
    }

    fn matching_slot(
        registered: [Option<Chord>; 2],
        thread_message: bool,
        message: u32,
        id: usize,
        key_data: isize,
    ) -> Option<usize> {
        if message != WM_HOTKEY || !thread_message {
            return None;
        }
        let slot = id.checked_sub(FIRST_ID)?;
        let chord = registered.get(slot).copied().flatten()?;
        let data = key_data as u32;
        let modifiers = data & 0xffff & !MOD_NOREPEAT;
        (modifiers == chord.modifiers && data >> 16 == chord.key).then_some(slot)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn dispatch_checks_native_message_owner_id_and_chord() {
            let primary = Chord::parse("Ctrl+Shift+F8").unwrap().0;
            let alternate = Chord::parse("Ctrl+Alt+F9").unwrap().0;
            let chord_data = |chord: Chord| ((chord.key << 16) | chord.modifiers) as isize;
            let bindings = [Some(primary), Some(alternate)];
            assert_eq!(
                matching_slot(bindings, true, WM_HOTKEY, FIRST_ID, chord_data(primary)),
                Some(0)
            );
            assert_eq!(
                matching_slot(
                    bindings,
                    true,
                    WM_HOTKEY,
                    FIRST_ID + 1,
                    chord_data(alternate)
                ),
                Some(1)
            );
            assert_eq!(
                matching_slot(bindings, true, WM_HOTKEY, FIRST_ID + 1, chord_data(primary)),
                None
            );
            assert_eq!(
                matching_slot(bindings, false, WM_HOTKEY, FIRST_ID, chord_data(primary)),
                None
            );
            assert_eq!(
                matching_slot(bindings, true, 0, FIRST_ID, chord_data(primary)),
                None
            );
            assert_eq!(
                matching_slot(bindings, true, WM_HOTKEY, FIRST_ID - 1, chord_data(primary)),
                None
            );
            assert_eq!(
                matching_slot(
                    [None, Some(alternate)],
                    true,
                    WM_HOTKEY,
                    FIRST_ID,
                    chord_data(primary)
                ),
                None
            );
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
                process::{self, Command, Stdio},
                time::Instant,
            };
            use windows_sys::Win32::{
                System::Threading::CREATE_NO_WINDOW, UI::WindowsAndMessaging::PostThreadMessageW,
            };

            let chord = Chord::parse("Ctrl+Alt+Shift+F22").unwrap().0;
            let requested = [Some(chord), None];
            if std::env::var_os(CHILD_MODE).is_some() {
                let (probe, conflict) = Worker::start(requested, |_| {}).unwrap();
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
                let (rebound, statuses) = Worker::start(requested, |_| {}).unwrap();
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
            let (owner, statuses) = Worker::start(requested, move |slot| {
                let _ = sink.send(slot);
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
            assert_eq!(dispatches.recv_timeout(Duration::from_secs(3)).unwrap(), 0);
            eprintln!("owned WM_HOTKEY dispatch acknowledged");

            let mut child = ChildGuard(
                Command::new(std::env::current_exe().unwrap())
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
