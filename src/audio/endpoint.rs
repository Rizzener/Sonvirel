use anyhow::{Context, Result, bail};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Media::Audio::{
    DEVICE_STATE_ACTIVE, EDataFlow, IMMDevice, IMMDeviceCollection, IMMDeviceEnumerator,
    MMDeviceEnumerator, eCapture, eConsole, eRender,
};
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree, STGM_READ};
use windows::core::{HSTRING, IUnknown, PWSTR};

use super::wave::WaveFormat;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    Capture,
    Render,
}

impl Flow {
    pub fn data_flow(self) -> EDataFlow {
        match self {
            Self::Capture => eCapture,
            Self::Render => eRender,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Capture => "вход",
            Self::Render => "выход",
        }
    }
}

#[derive(Clone, Debug)]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

impl DeviceInfo {
    pub fn display(&self) -> String {
        let marker = if self.is_default {
            " [по умолчанию]"
        } else {
            ""
        };
        format!("{}{}", self.name, marker)
    }
}

pub fn create_enumerator() -> Result<IMMDeviceEnumerator> {
    unsafe {
        CoCreateInstance::<_, IMMDeviceEnumerator>(
            &MMDeviceEnumerator,
            None::<&IUnknown>,
            CLSCTX_ALL,
        )
        .context("не удалось создать MMDeviceEnumerator")
    }
}

pub fn list_devices(flow: Flow) -> Result<Vec<DeviceInfo>> {
    let enumerator = create_enumerator()?;
    let default_id = default_device_id(&enumerator, flow).ok();
    let collection: IMMDeviceCollection = unsafe {
        enumerator
            .EnumAudioEndpoints(flow.data_flow(), DEVICE_STATE_ACTIVE)
            .context("не удалось перечислить аудиоустройства")?
    };
    let count = unsafe { collection.GetCount() }.context("не удалось получить число устройств")?;

    let mut devices = Vec::with_capacity(count as usize);
    for index in 0..count {
        let device = unsafe { collection.Item(index) }
            .with_context(|| format!("не удалось открыть устройство #{index}"))?;
        let id = device_id(&device)?;
        let name = device_name(&device).unwrap_or_else(|_| id.clone());
        devices.push(DeviceInfo {
            is_default: default_id.as_deref() == Some(id.as_str()),
            id,
            name,
        });
    }
    Ok(devices)
}

pub fn default_device_id(enumerator: &IMMDeviceEnumerator, flow: Flow) -> Result<String> {
    let device = unsafe { enumerator.GetDefaultAudioEndpoint(flow.data_flow(), eConsole) }
        .context("устройство по умолчанию недоступно")?;
    device_id(&device)
}

pub fn default_device(flow: Flow) -> Result<DeviceInfo> {
    let enumerator = create_enumerator()?;
    let device = unsafe { enumerator.GetDefaultAudioEndpoint(flow.data_flow(), eConsole) }
        .context("устройство по умолчанию недоступно")?;
    let id = device_id(&device)?;
    let name = device_name(&device).unwrap_or_else(|_| id.clone());
    Ok(DeviceInfo {
        id,
        name,
        is_default: true,
    })
}

pub fn device_by_id(id: &str) -> Result<IMMDevice> {
    let enumerator = create_enumerator()?;
    unsafe { enumerator.GetDevice(&HSTRING::from(id)) }
        .with_context(|| format!("устройство {id} не найдено (отключено или удалено)"))
}

pub fn mix_format(device: &IMMDevice) -> Result<WaveFormat> {
    let client: windows::Win32::Media::Audio::IAudioClient = unsafe {
        device
            .Activate(CLSCTX_ALL, None)
            .context("не удалось активировать IAudioClient")?
    };
    let ptr = unsafe { client.GetMixFormat() }.context("не удалось получить формат микшера")?;
    let result = unsafe { WaveFormat::copy_from_ptr(ptr) };
    unsafe { CoTaskMemFree(Some(ptr as *const _)) };
    result
}

pub fn device_id(device: &IMMDevice) -> Result<String> {
    let id = unsafe { device.GetId() }.context("не удалось получить идентификатор устройства")?;
    let result = unsafe { id.to_string() }.context("некорректный идентификатор устройства");
    unsafe { CoTaskMemFree(Some(id.0 as *const _)) };
    result
}

fn device_name(device: &IMMDevice) -> Result<String> {
    let store = unsafe { device.OpenPropertyStore(STGM_READ) }
        .context("не удалось открыть свойства устройства")?;
    let value = unsafe { store.GetValue(&PKEY_Device_FriendlyName) }
        .context("не удалось прочитать имя устройства")?;
    let name_ptr: PWSTR = unsafe { PropVariantToStringAlloc(&value) }
        .context("не удалось преобразовать имя устройства")?;
    let name = unsafe { name_ptr.to_string() }.context("некорректное имя устройства");
    unsafe { CoTaskMemFree(Some(name_ptr.0 as *const _)) };
    name
}

/// Resolve a user-facing selector: exact endpoint ID, `default`, a zero-based
/// index in the active-device list, or a case-insensitive substring of the name.
pub fn resolve(flow: Flow, selector: &str) -> Result<DeviceInfo> {
    let devices = list_devices(flow)?;
    if devices.is_empty() {
        bail!("нет активных устройств ({})", flow.label());
    }

    let selector = selector.trim();
    if selector.eq_ignore_ascii_case("default") {
        return default_device(flow);
    }

    if let Some(device) = devices.iter().find(|d| d.id == selector) {
        return Ok(device.clone());
    }

    if let Ok(index) = selector.parse::<usize>() {
        if let Some(device) = devices.get(index) {
            return Ok(device.clone());
        }
        bail!(
            "индекс {} вне списка (доступно 0..{})",
            index,
            devices.len() - 1
        );
    }

    let needle = selector.to_lowercase();
    let matches: Vec<_> = devices
        .iter()
        .filter(|d| d.name.to_lowercase().contains(&needle))
        .cloned()
        .collect();
    match matches.as_slice() {
        [device] => Ok(device.clone()),
        [] => bail!(
            "устройство «{selector}» не найдено среди активных устройств ({})",
            flow.label()
        ),
        _ => {
            let list = matches
                .iter()
                .map(|d| format!("  — {}", d.name))
                .collect::<Vec<_>>()
                .join("\n");
            bail!("неоднозначное имя «{selector}», подходят:\n{list}")
        }
    }
}

pub fn is_virtual_cable_output(name: &str) -> bool {
    let lower = name.to_lowercase();
    lower.contains("cable input")
        || lower.contains("vb-audio")
        || (lower.contains("cable") && lower.contains("input"))
}

/// The classic stereo `CABLE Input` endpoint. Package 46 also exposes
/// `CABLE In 16ch`, which must not be picked as the default route.
pub fn is_primary_cable_output(name: &str) -> bool {
    name.to_lowercase().contains("cable input")
}

pub fn is_virtual_cable_input(name: &str) -> bool {
    let lower = name.to_lowercase();
    lower.contains("cable output") || (lower.contains("cable") && lower.contains("output"))
}
