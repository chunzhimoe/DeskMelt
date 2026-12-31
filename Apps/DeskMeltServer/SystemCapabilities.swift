import CoreGraphics
import Darwin
import DMProtocol
import DMVideo
import Foundation
import Metal
import Synchronization

/// Auto-detected hardware and OS capabilities of this macOS host, plus minimum-requirement evaluation.
struct SystemCapabilities: Codable, Sendable, Equatable {
    var osVersion: String
    var osMajorVersion: Int
    var architecture: String
    var isAppleSilicon: Bool
    var cpuCoreCount: Int
    var gpuName: String?
    var h264HardwareEncode: Bool
    var hevcHardwareEncode: Bool
    var hevcLowLatencyEncode: Bool
    var screenCaptureKitAvailable: Bool
    var hasScreenRecordingPermission: Bool
    var hasAccessibilityPermission: Bool
    var meetsMinimumRequirements: Bool
    var warnings: [String]

    /// Evaluates minimum host requirements and actionable warnings from detected facts (pure, testable).
    static func evaluate(
        osMajorVersion: Int,
        osVersion: String,
        architecture: String,
        cpuCoreCount: Int,
        gpuName: String?,
        h264HardwareEncode: Bool,
        hevcHardwareEncode: Bool,
        hevcLowLatencyEncode: Bool,
        screenCaptureKitAvailable: Bool,
        hasScreenRecordingPermission: Bool,
        hasAccessibilityPermission: Bool
    ) -> SystemCapabilities {
        var warnings: [String] = []
        if osMajorVersion < 15 {
            warnings.append("macOS 15 or newer is required for full EasyApp server support.")
        }
        if cpuCoreCount < 2 {
            warnings.append("At least 2 CPU cores are recommended for smooth encoding.")
        }
        if !screenCaptureKitAvailable {
            warnings.append("ScreenCaptureKit is unavailable on this macOS version.")
        }
        if !h264HardwareEncode && !hevcHardwareEncode {
            warnings.append("VideoToolbox hardware H.264/HEVC encoding is unavailable; software encoding will be used with higher CPU usage.")
        } else if !hevcHardwareEncode {
            warnings.append("Hardware HEVC encoding is unavailable; H.264 hardware encoding will be used.")
        }
        if !hasScreenRecordingPermission {
            warnings.append("Screen Recording permission is not yet granted.")
        }
        if !hasAccessibilityPermission {
            warnings.append("Accessibility permission is not yet granted; remote input and AX background actions are unavailable.")
        }

        let meetsMinimum = osMajorVersion >= 15 && cpuCoreCount >= 2 && screenCaptureKitAvailable
        return SystemCapabilities(
            osVersion: osVersion,
            osMajorVersion: osMajorVersion,
            architecture: architecture,
            isAppleSilicon: architecture == "arm64",
            cpuCoreCount: cpuCoreCount,
            gpuName: gpuName,
            h264HardwareEncode: h264HardwareEncode,
            hevcHardwareEncode: hevcHardwareEncode,
            hevcLowLatencyEncode: hevcLowLatencyEncode,
            screenCaptureKitAvailable: screenCaptureKitAvailable,
            hasScreenRecordingPermission: hasScreenRecordingPermission,
            hasAccessibilityPermission: hasAccessibilityPermission,
            meetsMinimumRequirements: meetsMinimum,
            warnings: warnings
        )
    }

    /// Probes the current macOS host's real hardware and permission capabilities.
    static func detect() -> SystemCapabilities {
        let os = ProcessInfo.processInfo.operatingSystemVersion
        let osVersion = "macOS \(os.majorVersion).\(os.minorVersion).\(os.patchVersion)"
        #if arch(arm64)
        let arch = "arm64"
        #else
        let arch = "x86_64"
        #endif
        let cores = ProcessInfo.processInfo.activeProcessorCount
        let gpuName = MTLCreateSystemDefaultDevice()?.name
        let h264 = VideoHardwareCapabilities.encodeSupport(for: .h264)
        let hevc = VideoHardwareCapabilities.encodeSupport(for: .hevc)
        let sckAvailable = os.majorVersion >= 13 || (os.majorVersion == 12 && os.minorVersion >= 3)

        return evaluate(
            osMajorVersion: os.majorVersion,
            osVersion: osVersion,
            architecture: arch,
            cpuCoreCount: cores,
            gpuName: gpuName,
            h264HardwareEncode: h264 != .unavailable,
            hevcHardwareEncode: hevc != .unavailable,
            hevcLowLatencyEncode: hevc == .hardwareLowLatency,
            screenCaptureKitAvailable: sckAvailable,
            hasScreenRecordingPermission: CGPreflightScreenCaptureAccess(),
            hasAccessibilityPermission: AXWindowController.isTrusted
        )
    }
}

/// Measures the server process's real CPU usage percentage via Mach `task_info`.
/// Returns `nil` until two valid samples are available or if the kernel call fails — never fabricated.
final class ProcessCPUMonitor: Sendable {
    static let shared = ProcessCPUMonitor()

    private struct Sample: Sendable {
        var wallSeconds: TimeInterval
        var cpuSeconds: TimeInterval
    }

    private let previous = Mutex<Sample?>(nil)

    /// Samples process CPU usage (%) normalized by core count (`0...100`), or `nil` when unavailable.
    func samplePercent() -> Double? {
        guard let cpuSeconds = Self.currentProcessCPUSeconds() else { return nil }
        let wallSeconds = ProcessInfo.processInfo.systemUptime
        let cores = max(1, ProcessInfo.processInfo.activeProcessorCount)
        return previous.withLock { prev -> Double? in
            defer { prev = Sample(wallSeconds: wallSeconds, cpuSeconds: cpuSeconds) }
            guard let prev else { return nil }
            let wallDelta = wallSeconds - prev.wallSeconds
            let cpuDelta = cpuSeconds - prev.cpuSeconds
            guard wallDelta > 0.05, cpuDelta >= 0 else { return nil }
            return min(100.0, (cpuDelta / wallDelta) * 100.0 / Double(cores))
        }
    }

    private static func currentProcessCPUSeconds() -> TimeInterval? {
        var basicInfo = mach_task_basic_info()
        var basicCount = mach_msg_type_number_t(MemoryLayout<mach_task_basic_info>.size / MemoryLayout<natural_t>.size)
        let basicStatus = withUnsafeMutablePointer(to: &basicInfo) { ptr in
            ptr.withMemoryRebound(to: integer_t.self, capacity: Int(basicCount)) { intPtr in
                task_info(mach_task_self_, task_flavor_t(MACH_TASK_BASIC_INFO), intPtr, &basicCount)
            }
        }
        guard basicStatus == KERN_SUCCESS else { return nil }

        var threadInfo = task_thread_times_info()
        var threadCount = mach_msg_type_number_t(MemoryLayout<task_thread_times_info>.size / MemoryLayout<natural_t>.size)
        let threadStatus = withUnsafeMutablePointer(to: &threadInfo) { ptr in
            ptr.withMemoryRebound(to: integer_t.self, capacity: Int(threadCount)) { intPtr in
                task_info(mach_task_self_, task_flavor_t(TASK_THREAD_TIMES_INFO), intPtr, &threadCount)
            }
        }
        guard threadStatus == KERN_SUCCESS else { return nil }

        let terminated = timeValueSeconds(basicInfo.user_time) + timeValueSeconds(basicInfo.system_time)
        let live = timeValueSeconds(threadInfo.user_time) + timeValueSeconds(threadInfo.system_time)
        return terminated + live
    }

    private static func timeValueSeconds(_ tv: time_value_t) -> TimeInterval {
        TimeInterval(tv.seconds) + TimeInterval(tv.microseconds) / 1_000_000.0
    }
}
