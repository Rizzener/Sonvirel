//! Console control for the running prototype.
//!
//! The console is line based: commands are typed and confirmed with Enter.
//! Global hotkeys exist for cases where the console is not focused.

use std::io::{self, BufRead, IsTerminal};
use std::sync::Arc;
use std::thread;

use crossbeam_channel::Sender;

use crate::pipeline::{Control, Event, EventKind, send_event};

pub fn spawn_console(control: Arc<Control>, events: Sender<Event>) {
    if !io::stdin().is_terminal() {
        return;
    }

    let _ = thread::Builder::new()
        .name("sonvirel-console".to_string())
        .spawn(move || {
            let stdin = io::stdin();
            let mut line = String::new();

            loop {
                line.clear();
                match stdin.lock().read_line(&mut line) {
                    Ok(0) => break,
                    Ok(_) => {}
                    Err(_) => break,
                }

                match line.trim().to_lowercase().as_str() {
                    "" => {}
                    "m" | "mute" | "м" => {
                        let muted = control.toggle_mute();
                        send_event(
                            &events,
                            EventKind::Info,
                            if muted {
                                "Консоль: звук выключен (mute). Очереди очищаются."
                            } else {
                                "Консоль: звук включён."
                            },
                        );
                    }
                    "p" | "pause" | "п" => {
                        let paused = control.toggle_pause_capture();
                        send_event(
                            &events,
                            EventKind::Info,
                            if paused {
                                "Консоль: захват остановлен, физический вход будет закрыт."
                            } else {
                                "Консоль: захват возобновлён."
                            },
                        );
                    }
                    "q" | "quit" | "stop" | "выход" => {
                        send_event(&events, EventKind::Info, "Консоль: остановка.");
                        control.stop();
                        break;
                    }
                    "?" | "h" | "help" | "помощь" => {
                        send_event(
                            &events,
                            EventKind::Info,
                            "Команды: m — звук вкл/выкл, p — захват вкл/выкл, q — выход, ? — справка",
                        );
                    }
                    other => {
                        send_event(
                            &events,
                            EventKind::Warning,
                            format!(
                                "Неизвестная команда «{other}». Доступно: m, p, q, ? (нужен Enter)"
                            ),
                        );
                    }
                }
            }
        });
}
