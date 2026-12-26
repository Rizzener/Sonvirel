//! User-mode USB microphone. The audio thread only touches a bounded FIFO.
//! A separate worker handles USB/IP on a single ephemeral loopback socket.
use crate::audio::endpoint::{self, Flow};
use anyhow::{Context, Result, bail, ensure};
use std::collections::VecDeque;
use std::net::{Shutdown, TcpListener, TcpStream};
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
use windows::Win32::System::Threading::CreateMutexW;
use windows::core::w;

mod protocol;
#[cfg(test)]
mod tests;
mod usb;

pub const NAME: &str = "Sonvirel Virtual Microphone";
pub const SELECTOR: &str = "sonvirel";
pub(crate) const BATCH: usize = 480;
const CAPACITY: usize = 8192;
const PNP_TIMEOUT: Duration = Duration::from_secs(10);
const STALE: Duration = Duration::from_millis(100);
type Shared = Arc<Mutex<Queue>>;

pub fn is_microphone(name: &str) -> bool {
    name.to_ascii_lowercase().contains("sonvirel")
}

pub fn client_path() -> Result<PathBuf> {
    Ok(
        PathBuf::from(std::env::var_os("ProgramFiles").context("ProgramFiles")?)
            .join(r"USBip\usbip.exe"),
    )
}

fn client() -> Result<PathBuf> {
    let path = client_path()?;
    ensure!(
        path.is_file(),
        "Установите бесплатный USB/IP для Windows (usbip-win2 x64) в стандартную папку и обновите список устройств."
    );
    Ok(path)
}

pub fn probe() -> Result<()> {
    let result = Command::new(client()?)
        .arg("port")
        .creation_flags(0x08000000)
        .output()
        .context("Не удалось проверить USB/IP")?;
    ensure!(
        result.status.success(),
        "Контроллер USB/IP недоступен. Завершите установку usbip-win2 и обновите список устройств. {}",
        String::from_utf8_lossy(&result.stderr).trim()
    );
    Ok(())
}

#[derive(Default, Copy, Clone)]
pub(crate) struct Status {
    pub running: u32,
    pub queued: u32,
    pub underruns: u32,
    pub dropped: u32,
    pub primed: u32,
    // Equivalent continuous occupancy after subtracting the pending part
    // of the current USB transfer. Used for clock matching only.
    pub fill: u32,
}

struct Queue {
    pcm: VecDeque<i32>,
    status: Status,
    target: u32,
    last_write: Instant,
    last_read: Instant,
    error: Option<String>,
}

impl Queue {
    fn new() -> Self {
        Self {
            pcm: VecDeque::with_capacity(CAPACITY),
            status: Status::default(),
            target: 0,
            last_write: Instant::now(),
            last_read: Instant::now(),
            error: None,
        }
    }

    fn flush(&mut self) {
        self.pcm.clear();
        self.status.primed = 0;
        self.status.queued = 0;
        self.status.fill = 0;
        self.target = 0;
    }

    fn set_running(&mut self, running: bool) {
        self.flush();
        self.status.running = running as u32;
        self.last_read = Instant::now();
    }

    fn push(&mut self, samples: &[f32], target: u32) -> Status {
        if self.last_read.elapsed() > STALE {
            self.set_running(false);
        }
        if self.status.running == 0 {
            return self.status;
        }
        if self.last_write.elapsed() > STALE {
            self.flush();
        }
        self.last_write = Instant::now();
        if self.pcm.len() + samples.len() > CAPACITY {
            self.status.dropped = self.status.dropped.wrapping_add(self.pcm.len() as u32);
            self.flush();
        }
        self.pcm.extend(samples.iter().copied().map(pcm32));
        self.status.queued = self.pcm.len() as u32;
        self.target = target;
        let pending = (self.last_read.elapsed().as_secs_f64() * 48000.0).round() as u32;
        self.status.fill = self.status.queued.saturating_sub(pending);
        self.status
    }

    fn read(&mut self, bytes: &mut [u8]) {
        self.last_read = Instant::now();
        self.status.running = 1;
        if self.last_write.elapsed() > STALE {
            self.flush();
        }
        bytes.fill(0);
        // Windows typically batches ten 1 ms packets. When starting,
        // pad the front of the first batch instead of waiting a whole
        // extra transfer or prematurely emptying a partially filled FIFO.
        let mut skip = 0;
        if self.status.primed == 0 {
            let since_write = (self.last_write.elapsed().as_secs_f64() * 48000.0).round() as u32;
            let reserve = self.target.saturating_sub(since_write) as usize;
            let available = self.pcm.len().saturating_sub(reserve);
            if available == 0 {
                return;
            }
            skip = bytes.len().saturating_sub(available * 4);
            self.status.primed = 1;
        }
        for frame in bytes[skip..].chunks_exact_mut(4) {
            let Some(sample) = self.pcm.pop_front() else {
                self.status.underruns = self.status.underruns.wrapping_add(1);
                self.flush();
                break;
            };
            frame.copy_from_slice(&sample.to_le_bytes());
        }
        self.status.queued = self.pcm.len() as u32;
    }

    fn check(&self) -> Result<()> {
        if let Some(error) = &self.error {
            bail!("Связь с USB/IP прервана: {error}");
        }
        Ok(())
    }
}

fn pcm32(x: f32) -> i32 {
    if x.is_finite() {
        (x * 2147483648.0).round() as i32
    } else {
        0
    }
}

// Keep a named kernel object alive for the lifetime of the endpoint. Checking
// the list alone races another GUI/CLI instance during USB enumeration.
fn claim_device() -> Result<OwnedHandle> {
    // SAFETY: immutable UTF-16 literal and default non-inheritable attributes.
    // We only use the object's lifetime, never thread-specific mutex ownership.
    let handle = unsafe { CreateMutexW(None, false, w!("Local\\Sonvirel.VirtualMicrophone.v1")) }?;
    // SAFETY: read the calling thread's last error immediately after creation.
    let existing = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    // SAFETY: CreateMutexW returned a valid handle owned by this caller.
    let handle = unsafe { OwnedHandle::from_raw_handle(handle.0) };
    ensure!(
        !existing,
        "Виртуальный микрофон уже используется другим экземпляром Sonvirel."
    );
    Ok(handle)
}

fn present() -> Result<bool> {
    Ok(endpoint::list_devices(Flow::Capture)?
        .iter()
        .any(|d| is_microphone(&d.name)))
}

pub(crate) struct Connection {
    _claim: OwnedHandle,
    shared: Shared,
    socket: TcpStream,
    worker: Option<JoinHandle<()>>,
}

impl Connection {
    pub fn acquire() -> Result<Self> {
        let cli = client()?;
        let claim = claim_device()?;
        // Closing the old socket starts asynchronous PnP removal. A rapid
        // stop/start can still see that old endpoint for several seconds.
        let removing = Instant::now();
        while present()? {
            ensure!(
                removing.elapsed() < PNP_TIMEOUT,
                "Предыдущий микрофон Sonvirel всё ещё подключён. Проверьте устройства USB/IP."
            );
            thread::sleep(Duration::from_millis(50));
        }
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let id = windows::core::GUID::new()?.to_u128();
        let bus = format!("1-{:024x}", id & ((1u128 << 96) - 1));
        let mut child = Command::new(cli)
            .args([
                "--tcp-port",
                &port.to_string(),
                "attach",
                "-r",
                "127.0.0.1",
                "-b",
                &bus,
                "--once",
                "--receive-mode",
                "low-latency",
            ])
            .creation_flags(0x08000000) // CREATE_NO_WINDOW
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("Не удалось запустить USB/IP")?;
        let started = Instant::now();
        let connection = loop {
            if let Ok((mut stream, _)) = listener.accept() {
                stream.set_nonblocking(false)?;
                stream.set_nodelay(true)?;
                stream.set_read_timeout(Some(Duration::from_secs(2)))?;
                stream.set_write_timeout(Some(Duration::from_secs(2)))?;
                if protocol::import(&mut stream, &bus).is_ok() {
                    stream.set_read_timeout(None)?;
                    break Some(Self::start(stream, claim)?);
                }
            }
            if child.try_wait()?.is_some() {
                break None;
            }
            if started.elapsed() > Duration::from_secs(8) {
                let _ = child.kill();
                break None;
            }
            thread::sleep(Duration::from_millis(5));
        };
        drop(listener);
        while child.try_wait()?.is_none() {
            if started.elapsed() > Duration::from_secs(12) {
                let _ = child.kill();
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        let output = child.wait_with_output()?;
        ensure!(
            output.status.success(),
            "USB/IP attach ({}): {} {}",
            output.status,
            String::from_utf8_lossy(&output.stdout).trim(),
            String::from_utf8_lossy(&output.stderr).trim()
        );
        let conn = connection.context("USB/IP не подключился к локальному микрофону")?;
        // Never start physical capture before Windows exposes the new endpoint.
        let attaching = Instant::now();
        while attaching.elapsed() < PNP_TIMEOUT {
            conn.shared.lock().unwrap().check()?;
            if present()? {
                return Ok(conn);
            }
            thread::sleep(Duration::from_millis(100));
        }
        bail!("Windows не создала устройство {NAME}. Проверьте драйвер USB/IP и настройки звука.")
    }

    fn start(socket: TcpStream, claim: OwnedHandle) -> Result<Self> {
        let shared = Arc::new(Mutex::new(Queue::new()));
        let queue = shared.clone();
        let stream = socket.try_clone()?;
        let worker = thread::Builder::new()
            .name("sonvirel-usb".into())
            .spawn(move || {
                if let Err(e) = protocol::serve(stream, &queue) {
                    queue.lock().unwrap().error = Some(format!("{e:#}"));
                }
            })?;
        Ok(Self {
            _claim: claim,
            shared,
            socket,
            worker: Some(worker),
        })
    }

    pub fn push(&self, samples: &[f32], target: u32) -> Result<Status> {
        ensure!(!samples.is_empty() && samples.len() <= BATCH);
        let mut queue = self.shared.lock().unwrap();
        queue.check()?;
        Ok(queue.push(samples, target))
    }

    pub fn check(&self) -> Result<()> {
        self.shared.lock().unwrap().check()
    }

    pub fn flush(&self) -> Result<()> {
        let mut queue = self.shared.lock().unwrap();
        queue.check()?;
        queue.flush();
        Ok(())
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.shared.lock().unwrap().set_running(false);
        // --once prevents reconnection. Closing this specific socket only
        // removes our emulated microphone, never another USB/IP device.
        let _ = self.socket.shutdown(Shutdown::Both);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
