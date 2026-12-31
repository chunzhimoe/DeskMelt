//! Windows hardware capability auto-detection (OS build, logical CPU cores, DXGI adapter vendor/name, WGC,
//! hardware/software H.264 & HEVC encoders, and WASAPI process vs device loopback support).

use windows::Graphics::Capture::GraphicsCaptureSession;
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::core::Interface;

use crate::capabilities::SystemCapabilities;
use crate::encoding::Capabilities as EncodingCapabilities;

/// Probes the current Windows host's OS build, CPU cores, DXGI adapter, WGC support, and hardware encoders.
pub fn probe(encoding: &EncodingCapabilities) -> SystemCapabilities {
    let os_build = read_windows_build();
    let os_display_version = read_windows_display_version();
    let cpu_logical_cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
    let (gpu_vendor_id, gpu_adapter_name) = probe_dxgi_adapter();
    let supports_wgc = GraphicsCaptureSession::IsSupported().unwrap_or(false);

    SystemCapabilities::evaluate(
        os_build,
        os_display_version,
        cpu_logical_cores,
        gpu_vendor_id,
        gpu_adapter_name,
        encoding,
        supports_wgc,
    )
}

fn probe_dxgi_adapter() -> (u32, Option<String>) {
    let Ok(device) = crate::win::d3d::create_device() else {
        return (0, None);
    };
    let Ok(dxgi) = device.cast::<IDXGIDevice>() else {
        return (0, None);
    };
    let Ok(adapter) = (unsafe { dxgi.GetAdapter() }) else {
        return (0, None);
    };
    let Ok(desc) = (unsafe { adapter.GetDesc() }) else {
        return (0, None);
    };
    let end = desc.Description.iter().position(|&c| c == 0).unwrap_or(desc.Description.len());
    let name = String::from_utf16_lossy(&desc.Description[..end]).trim().to_string();
    (desc.VendorId, (!name.is_empty()).then_some(name))
}

fn read_registry_string(value_name: &str) -> Option<String> {
    use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
    use windows::core::{HSTRING, PCWSTR, w};

    let subkey = w!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion");
    let value = HSTRING::from(value_name);
    let mut size = 0u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            subkey,
            PCWSTR(value.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut size),
        )
    };
    if status.is_err() || size < 2 {
        return None;
    }
    let mut buf = vec![0u16; (size as usize).div_ceil(2)];
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            subkey,
            PCWSTR(value.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if status.is_err() {
        return None;
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let s = String::from_utf16_lossy(&buf[..end]).trim().to_string();
    (!s.is_empty()).then_some(s)
}

fn read_windows_build() -> Option<u32> {
    read_registry_string("CurrentBuildNumber")
        .or_else(|| read_registry_string("CurrentBuild"))
        .and_then(|s| s.parse::<u32>().ok())
}

fn read_windows_display_version() -> Option<String> {
    read_registry_string("DisplayVersion").or_else(|| read_registry_string("ReleaseId"))
}
