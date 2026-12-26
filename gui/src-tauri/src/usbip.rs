use anyhow::{Context, Result, bail, ensure};
use sonvirel::audio::virtual_mic;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::os::windows::{
    ffi::OsStrExt,
    fs::OpenOptionsExt,
    io::{AsRawHandle, FromRawHandle, OwnedHandle},
};
use std::path::Path;
use std::sync::Mutex;
use windows_sys::Win32::{
    Foundation::WAIT_OBJECT_0,
    System::Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject},
    UI::Shell::{SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW},
};
use windows_sys::w;

const INSTALLER: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/usbip.bin"));
static INSTALL: Mutex<()> = Mutex::new(());

pub fn missing() -> bool {
    virtual_mic::client_path().is_ok_and(|path| matches!(path.try_exists(), Ok(false)))
}

#[tauri::command]
pub async fn install_usbip() -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(install)
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("{e:#}"))
}

fn install() -> Result<()> {
    let _guard = INSTALL
        .try_lock()
        .map_err(|_| anyhow::anyhow!("Установка USB/IP уже выполняется."))?;
    if !missing() {
        return virtual_mic::probe();
    }
    let dir = std::env::temp_dir().join(format!("Sonvirel-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&dir)?;
    let path = dir.join("USBip-0.9.8.1-x64.exe");
    let result = extract_and_run(&path, run_elevated);
    let _ = fs::remove_file(&path);
    let _ = fs::remove_dir(&dir);
    check_exit(result?)?;
    virtual_mic::probe().context("После установки USB/IP перезагрузите Windows.")
}

fn extract_and_run(path: &Path, run: impl FnOnce(&Path) -> Result<u32>) -> Result<u32> {
    fs::File::create_new(path)?.write_all(INSTALLER)?;
    // Keep write and delete sharing disabled through the elevation prompt.
    let mut file = OpenOptions::new().read(true).share_mode(1).open(path)?;
    let mut data = Vec::with_capacity(INSTALLER.len());
    (&mut file)
        .take(INSTALLER.len() as u64 + 1)
        .read_to_end(&mut data)?;
    ensure!(data == INSTALLER, "Повреждён установщик USB/IP.");
    run(path)
}

fn run_elevated(path: &Path) -> Result<u32> {
    let name: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: w!("runas"),
        lpFile: name.as_ptr(),
        lpParameters: w!(
            "/SP- /SILENT /TYPE=compact /NORESTART /RESTARTEXITCODE=3010 /NOCLOSEAPPLICATIONS"
        ),
        nShow: 1,
        ..Default::default()
    };
    // The UTF-16 buffers live through ShellExecuteExW. Only the installer runs elevated.
    unsafe {
        if ShellExecuteExW(&mut info) == 0 {
            let err = io::Error::last_os_error();
            if err.raw_os_error() == Some(1223) {
                bail!("Установка USB/IP отменена.");
            }
            return Err(err.into());
        }
        ensure!(
            !info.hProcess.is_null(),
            "Не удалось запустить установщик USB/IP."
        );
        let process = OwnedHandle::from_raw_handle(info.hProcess);
        let mut code = 0;
        if WaitForSingleObject(process.as_raw_handle(), INFINITE) != WAIT_OBJECT_0
            || GetExitCodeProcess(process.as_raw_handle(), &mut code) == 0
        {
            return Err(io::Error::last_os_error().into());
        }
        Ok(code)
    }
}

fn check_exit(code: u32) -> Result<()> {
    match code {
        0 => Ok(()),
        3010 => bail!("USB/IP установлен. Перезагрузите Windows и снова запустите Sonvirel."),
        2 | 5 => bail!("Установка USB/IP отменена."),
        _ => bail!("Ошибка установки USB/IP (код {code})."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_requires_success_before_capture() {
        assert!(check_exit(0).is_ok());
        for code in [2, 5, 3010, 1] {
            assert!(check_exit(code).is_err());
        }
    }

    #[test]
    fn embedded_installer_is_extracted_and_locked() {
        let path = std::env::temp_dir().join(format!("{}.exe", uuid::Uuid::new_v4()));
        extract_and_run(&path, |p| {
            assert_eq!(fs::read(p)?, INSTALLER);
            assert!(OpenOptions::new().write(true).open(p).is_err());
            Ok(0)
        })
        .unwrap();
        fs::remove_file(path).unwrap();
    }
}
