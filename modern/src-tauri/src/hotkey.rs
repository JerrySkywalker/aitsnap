// SPDX-License-Identifier: Apache-2.0
#[cfg(windows)]
mod native {
    use std::{ptr::null_mut, sync::mpsc, thread, time::Duration};
    use tauri::AppHandle;
    use windows_sys::Win32::{
        System::Threading::GetCurrentThreadId,
        UI::{
            Input::KeyboardAndMouse::{
                MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, RegisterHotKey, UnregisterHotKey, VK_F8,
            },
            WindowsAndMessaging::{
                GetMessageW, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, WM_HOTKEY, WM_QUIT,
            },
        },
    };

    pub struct Hotkey {
        thread_id: u32,
        worker: Option<thread::JoinHandle<()>>,
    }

    impl Hotkey {
        pub fn is_active(&self) -> bool {
            self.worker
                .as_ref()
                .is_some_and(|worker| !worker.is_finished())
        }
    }

    impl Drop for Hotkey {
        fn drop(&mut self) {
            // WM_QUIT is sent only to the thread owned by this handle.
            let posted = unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, 0, 0) };
            if posted != 0 {
                if let Some(worker) = self.worker.take() {
                    let _ = worker.join();
                }
            }
        }
    }

    pub fn register(app: AppHandle) -> Option<Hotkey> {
        let (result, ready) = mpsc::sync_channel(1);
        let worker = thread::Builder::new()
            .name("aitsnap-hotkey".into())
            .spawn(move || unsafe {
                let mut message = MSG::default();
                // Establish the thread queue before advertising its ID to the owner.
                PeekMessageW(&mut message, null_mut(), 0, 0, PM_NOREMOVE);
                const ID: i32 = 1;
                if RegisterHotKey(
                    null_mut(),
                    ID,
                    MOD_CONTROL | MOD_SHIFT | MOD_NOREPEAT,
                    u32::from(VK_F8),
                ) == 0
                {
                    let _ = result.send(None);
                    return;
                }
                if result.send(Some(GetCurrentThreadId())).is_err() {
                    UnregisterHotKey(null_mut(), ID);
                    return;
                }
                while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
                    if message.message == WM_HOTKEY && message.wParam == ID as usize {
                        let focus = app.clone();
                        let _ = app.run_on_main_thread(move || crate::front(&focus));
                    }
                }
                UnregisterHotKey(null_mut(), ID);
            })
            .ok()?;
        let thread_id = ready.recv_timeout(Duration::from_secs(3)).ok()??;
        Some(Hotkey {
            thread_id,
            worker: Some(worker),
        })
    }
}

#[cfg(windows)]
pub use native::{Hotkey, register};

#[cfg(not(windows))]
pub struct Hotkey;

#[cfg(not(windows))]
impl Hotkey {
    pub fn is_active(&self) -> bool {
        false
    }
}

#[cfg(not(windows))]
pub fn register(_: tauri::AppHandle) -> Option<Hotkey> {
    None
}
