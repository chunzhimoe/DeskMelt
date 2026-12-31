//! Cross-platform hardware capability summary and minimum-requirement evaluation for Windows hosts (targeting
//! Windows 10 Enterprise LTSC 2021 Build 19044+ and Windows 11).

use serde::{Deserialize, Serialize};

use crate::encoding::Capabilities as EncodingCapabilities;

/// Minimum supported Windows 10 build (Windows 10 1903 / WGC baseline; LTSC 2021 is 19044).
pub const MIN_WINDOWS_BUILD: u32 = 18362;
/// Minimum Windows build supporting `VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK`.
pub const PROCESS_LOOPBACK_MIN_BUILD: u32 = 20348;

/// Hardware video encoder vendor classification derived from PCI vendor ID or adapter description.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GpuVendor {
    NvidiaNvenc,
    IntelQsv,
    AmdAmf,
    SoftwareOrUnknown,
}

impl GpuVendor {
    pub fn classify(vendor_id: u32, adapter_name: &str) -> Self {
        match vendor_id {
            0x10DE => return Self::NvidiaNvenc,
            0x8086 => return Self::IntelQsv,
            0x1002 | 0x1022 => return Self::AmdAmf,
            _ => {}
        }
        let lower = adapter_name.to_ascii_lowercase();
        if lower.contains("nvidia") || lower.contains("geforce") || lower.contains("quadro") || lower.contains("rtx") {
            Self::NvidiaNvenc
        } else if lower.contains("intel") || lower.contains("iris") || lower.contains("uhd") || lower.contains("arc") {
            Self::IntelQsv
        } else if lower.contains("amd") || lower.contains("radeon") {
            Self::AmdAmf
        } else {
            Self::SoftwareOrUnknown
        }
    }

    pub const fn encoder_family(self) -> &'static str {
        match self {
            Self::NvidiaNvenc => "NVENC",
            Self::IntelQsv => "Quick Sync (QSV)",
            Self::AmdAmf => "AMF",
            Self::SoftwareOrUnknown => "Software / Generic",
        }
    }
}

/// Auto-detected host hardware and OS capabilities.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemCapabilities {
    pub os_build: Option<u32>,
    pub os_display_version: Option<String>,
    pub cpu_logical_cores: usize,
    pub gpu_adapter_name: Option<String>,
    pub gpu_vendor: GpuVendor,
    pub has_hardware_h264: bool,
    pub has_hardware_hevc: bool,
    pub has_software_h264_fallback: bool,
    pub supports_wgc: bool,
    pub supports_wasapi_process_loopback: bool,
    pub supports_wasapi_device_loopback: bool,
    pub meets_minimum_requirements: bool,
    pub warnings: Vec<String>,
}

impl SystemCapabilities {
    /// Builds a `SystemCapabilities` report and evaluates minimum requirements + actionable warnings.
    #[allow(clippy::too_many_arguments)]
    pub fn evaluate(
        os_build: Option<u32>,
        os_display_version: Option<String>,
        cpu_logical_cores: usize,
        gpu_vendor_id: u32,
        gpu_adapter_name: Option<String>,
        encoding: &EncodingCapabilities,
        supports_wgc: bool,
    ) -> Self {
        let gpu_adapter_name = gpu_adapter_name.or_else(|| encoding.gpu_name.clone());
        let gpu_vendor = GpuVendor::classify(gpu_vendor_id, gpu_adapter_name.as_deref().unwrap_or(""));
        let has_hardware_h264 = encoding.h264_encoder.is_some();
        let has_hardware_hevc = encoding.hevc_encoder.is_some();
        let has_software_h264_fallback = true;
        let supports_wasapi_process_loopback = os_build.is_some_and(|b| b >= PROCESS_LOOPBACK_MIN_BUILD);
        let supports_wasapi_device_loopback = true;

        let mut warnings = Vec::new();
        let mut meets = true;

        if let Some(build) = os_build {
            if build < MIN_WINDOWS_BUILD {
                meets = false;
                warnings.push(format!(
                    "Windows build {build} is below minimum supported build {MIN_WINDOWS_BUILD} (Windows 10 1903+)."
                ));
            } else if build < PROCESS_LOOPBACK_MIN_BUILD {
                warnings.push(format!(
                    "Windows build {build} (e.g. Win10 LTSC 2021) uses WASAPI default render device loopback fallback."
                ));
            }
        }
        if !supports_wgc {
            meets = false;
            warnings.push("Windows.Graphics.Capture is unavailable on this system.".to_string());
        }
        if cpu_logical_cores < 2 {
            warnings.push("Fewer than 2 logical CPU cores detected; video streaming performance may be limited.".to_string());
        }
        if !has_hardware_h264 && !has_hardware_hevc {
            warnings.push("No hardware H.264/HEVC encoder detected; falling back to software H.264 encoding.".to_string());
        }

        Self {
            os_build,
            os_display_version,
            cpu_logical_cores,
            gpu_adapter_name,
            gpu_vendor,
            has_hardware_h264,
            has_hardware_hevc,
            has_software_h264_fallback,
            supports_wgc,
            supports_wasapi_process_loopback,
            supports_wasapi_device_loopback,
            meets_minimum_requirements: meets,
            warnings,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evaluates_win10_ltsc_2021_and_gpu_vendors_accurately() {
        let enc = EncodingCapabilities {
            gpu_name: Some("NVIDIA GeForce RTX 3060".into()),
            h264_encoder: Some("NVIDIA H.264 Encoder MFT".into()),
            hevc_encoder: Some("NVIDIA HEVC Encoder MFT".into()),
            h264_unavailable: None,
            hevc_unavailable: None,
            needs_size_multiple_of_four: false,
        };
        let ltsc = SystemCapabilities::evaluate(
            Some(19044),
            Some("21H2".into()),
            8,
            0x10DE,
            Some("NVIDIA GeForce RTX 3060".into()),
            &enc,
            true,
        );
        assert!(ltsc.meets_minimum_requirements);
        assert_eq!(ltsc.gpu_vendor, GpuVendor::NvidiaNvenc);
        assert!(!ltsc.supports_wasapi_process_loopback);
        assert!(ltsc.supports_wasapi_device_loopback);
        assert!(ltsc.warnings.iter().any(|w| w.contains("19044")));

        assert_eq!(GpuVendor::classify(0x8086, "Intel(R) UHD Graphics 770"), GpuVendor::IntelQsv);
        assert_eq!(GpuVendor::classify(0x1002, "AMD Radeon RX 6700 XT"), GpuVendor::AmdAmf);
        assert_eq!(GpuVendor::classify(0, "Microsoft Basic Render Driver"), GpuVendor::SoftwareOrUnknown);

        let no_wgc = SystemCapabilities::evaluate(
            Some(17763),
            None,
            4,
            0,
            None,
            &EncodingCapabilities::default(),
            false,
        );
        assert!(!no_wgc.meets_minimum_requirements);
        assert!(no_wgc.warnings.len() >= 3);
    }
}
