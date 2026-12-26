//! Global hotkeys registered on a dedicated thread message queue.
//!
//! `RegisterHotKey` with no window posts `WM_HOTKEY` to the calling thread's
//! queue, so the thread only needs a `PeekMessageW` loop. The hotkeys work even
//! when the console is not focused.

use std::sync::Arc;
use std::thread;
use std::time::Duration;

use crossbeam_channel::Sender;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, RegisterHotKey,
    UnregisterHotKey,
};
use windows::Win32::UI::WindowsAndMessaging::{
    MSG, PM_NOREMOVE, PM_REMOVE, PeekMessageW, WM_HOTKEY,
};

use crate::pipeline::{Control, Event, EventKind, send_event};

const ID_MUTE: i32 = 1;
const ID_PAUSE: i32 = 2;
const ID_QUIT: i32 = 3;

const VK_M: u32 = b'M' as u32;
const VK_P: u32 = b'P' as u32;
const VK_Q: u32 = b'Q' as u32;

pub fn spawn(control: Arc<Control>, events: Sender<Event>) {
    let _ = thread::Builder::new()
        .name("sonvirel-hotkeys".to_string())
        .spawn(move || {
            let mut message = MSG::default();

            // Make sure this thread has a message queue before registering
            // window-less hotkeys.
            unsafe {
                let _ = PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE);
            }

            let mut registered = Vec::new();
            let mut chosen = Vec::new();
            let mut failed = Vec::new();

            let candidates = [
                ("Ctrl+Alt", HOT_KEY_MODIFIERS(MOD_CONTROL.0 | MOD_ALT.0 | MOD_NOREPEAT.0)),
                (
                    "Ctrl+Alt+Shift",
                    HOT_KEY_MODIFIERS(
                        MOD_CONTROL.0 | MOD_ALT.0 | MOD_SHIFT.0 | MOD_NOREPEAT.0,
                    ),
                ),
                ("Ctrl+Shift", HOT_KEY_MODIFIERS(MOD_CONTROL.0 | MOD_SHIFT.0 | MOD_NOREPEAT.0)),
                ("Alt+Shift", HOT_KEY_MODIFIERS(MOD_ALT.0 | MOD_SHIFT.0 | MOD_NOREPEAT.0)),
            ];

            for (id, vk, key, action) in [
                (ID_MUTE, VK_M, "M", "звук"),
                (ID_PAUSE, VK_P, "P", "захват"),
                (ID_QUIT, VK_Q, "Q", "выход"),
            ] {
                let mut assigned = false;
                let mut last_error = None;
                for (mod_label, mods) in candidates {
                    match unsafe { RegisterHotKey(None, id, mods, vk) } {
                        Ok(()) => {
                            registered.push(id);
                            chosen.push(format!("{action} {mod_label}+{key}"));
                            assigned = true;
                            break;
                        }
                        Err(error) => last_error = Some(error),
                    }
                }
                if !assigned {
                    let error = last_error
                        .map(|error| error.to_string())
                        .unwrap_or_else(|| "неизвестная ошибка".to_string());
                    failed.push(format!("{action}: {error}"));
                }
            }

            if !chosen.is_empty() {
                send_event(
                    &events,
                    EventKind::Info,
                    format!("Горячие клавиши: {}", chosen.join(" | ")),
                );
            }
            for error in failed {
                send_event(
                    &events,
                    EventKind::Warning,
                    format!(
                        "Не удалось назначить {error}. Возможно, комбинация занята другим приложением."
                    ),
                );
            }

            while !control.is_stopped() {
                while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
                    if message.message != WM_HOTKEY {
                        continue;
                    }
                    match message.wParam.0 as i32 {
                        ID_MUTE => {
                            let muted = control.toggle_mute();
                            send_event(
                                &events,
                                EventKind::Info,
                                if muted {
                                    "Горячая клавиша: звук выключен (mute)."
                                } else {
                                    "Горячая клавиша: звук включён."
                                },
                            );
                        }
                        ID_PAUSE => {
                            let paused = control.toggle_pause_capture();
                            send_event(
                                &events,
                                EventKind::Info,
                                if paused {
                                    "Горячая клавиша: захват остановлен."
                                } else {
                                    "Горячая клавиша: захват возобновлён."
                                },
                            );
                        }
                        ID_QUIT => {
                            send_event(&events, EventKind::Info, "Горячая клавиша: остановка.");
                            control.stop();
                        }
                        _ => {}
                    }
                }
                thread::sleep(Duration::from_millis(30));
            }

            for id in registered {
                unsafe {
                    let _ = UnregisterHotKey(None, id);
                }
            }
        });
}
