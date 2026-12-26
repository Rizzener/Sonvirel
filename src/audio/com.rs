use anyhow::{Context, Result};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};

/// Keeps the calling thread inside a COM multi-threaded apartment for its lifetime.
///
/// `CoInitializeEx` returns `S_FALSE` when the apartment has already been initialized
/// on this thread. Both `S_OK` and `S_FALSE` require a matching `CoUninitialize`.
pub struct ComGuard {
    initialized: bool,
}

impl ComGuard {
    pub fn init_mta() -> Result<Self> {
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        // RPC_E_CHANGED_MODE means another apartment model was already selected.
        // In that case we do not own the initialization and must not call CoUninitialize.
        if hr.is_err() {
            let code = hr.0;
            if code == windows::Win32::Foundation::RPC_E_CHANGED_MODE.0 {
                return Ok(Self { initialized: false });
            }
            return Err(windows::core::Error::from_hresult(hr))
                .context("не удалось инициализировать COM (MTA)");
        }
        Ok(Self { initialized: true })
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.initialized {
            unsafe { CoUninitialize() };
        }
    }
}
