import Foundation

/// Real-time stream performance telemetry snapshot.
/// Optional hardware counters (`cpuUsagePercent`, `gpuUsagePercent`, `rttMs`, `encodeMs`, `decodeMs`)
/// MUST remain `nil` whenever a real measurement is unavailable — never fabricated.
public struct StreamPerfSnapshot: Codable, Sendable, Equatable {
    public var rttMs: Double?
    public var encodeMs: Double?
    public var decodeMs: Double?
    public var fps: Double
    public var bitrateKbps: Double
    public var packetLossPercent: Double
    public var cpuUsagePercent: Double?
    public var gpuUsagePercent: Double?
    public var codec: String
    public var hardwareAccelerated: Bool
    public var idleThrottled: Bool

    public init(
        rttMs: Double? = nil,
        encodeMs: Double? = nil,
        decodeMs: Double? = nil,
        fps: Double = 0,
        bitrateKbps: Double = 0,
        packetLossPercent: Double = 0,
        cpuUsagePercent: Double? = nil,
        gpuUsagePercent: Double? = nil,
        codec: String = "",
        hardwareAccelerated: Bool = false,
        idleThrottled: Bool = false
    ) {
        self.rttMs = rttMs
        self.encodeMs = encodeMs
        self.decodeMs = decodeMs
        self.fps = fps
        self.bitrateKbps = bitrateKbps
        self.packetLossPercent = packetLossPercent
        self.cpuUsagePercent = cpuUsagePercent
        self.gpuUsagePercent = gpuUsagePercent
        self.codec = codec
        self.hardwareAccelerated = hardwareAccelerated
        self.idleThrottled = idleThrottled
    }
}

// parity: P-perf-stats
/// Rolling-window performance telemetry aggregator computing FPS, bitrate (kbps),
/// packet loss percentage, and EWMA encode/decode/RTT latencies from real samples.
public struct PerfStatsAggregator: Sendable, Equatable {
    public static let defaultEwmaAlpha: Double = 0.25
    public static let defaultWindowMs: UInt64 = 1000

    private struct FrameSample: Sendable, Equatable {
        var timestampMs: UInt64
        var bytes: UInt64
    }

    private struct PacketSample: Sendable, Equatable {
        var timestampMs: UInt64
        var received: UInt64
        var lost: UInt64
    }

    public var codec: String
    public var hardwareAccelerated: Bool
    public var idleThrottled: Bool
    public var cpuUsagePercent: Double?
    public var gpuUsagePercent: Double?
    public let ewmaAlpha: Double

    private var frames: [FrameSample] = []
    private var packets: [PacketSample] = []
    private var ewmaRttMs: Double?
    private var ewmaEncodeMs: Double?
    private var ewmaDecodeMs: Double?

    public init(
        codec: String = "",
        hardwareAccelerated: Bool = false,
        idleThrottled: Bool = false,
        ewmaAlpha: Double = defaultEwmaAlpha
    ) {
        self.codec = codec
        self.hardwareAccelerated = hardwareAccelerated
        self.idleThrottled = idleThrottled
        self.ewmaAlpha = min(max(ewmaAlpha, 0.01), 1.0)
    }

    /// Records a single encoded or decoded video frame sample.
    public mutating func recordFrame(
        timestampMs: UInt64,
        bytes: UInt64,
        encodeMs: Double? = nil,
        decodeMs: Double? = nil
    ) {
        frames.append(FrameSample(timestampMs: timestampMs, bytes: bytes))
        if let encodeMs, encodeMs.isFinite, encodeMs >= 0 {
            ewmaEncodeMs = Self.updateEwma(current: ewmaEncodeMs, sample: encodeMs, alpha: ewmaAlpha)
        }
        if let decodeMs, decodeMs.isFinite, decodeMs >= 0 {
            ewmaDecodeMs = Self.updateEwma(current: ewmaDecodeMs, sample: decodeMs, alpha: ewmaAlpha)
        }
    }

    /// Records a measured network round-trip time sample in milliseconds.
    public mutating func recordRtt(ms: Double) {
        guard ms.isFinite, ms >= 0 else { return }
        ewmaRttMs = Self.updateEwma(current: ewmaRttMs, sample: ms, alpha: ewmaAlpha)
    }

    /// Records received and lost packet/frame counts at `timestampMs`.
    public mutating func recordPacketOutcome(timestampMs: UInt64, received: UInt64, lost: UInt64) {
        packets.append(PacketSample(timestampMs: timestampMs, received: received, lost: lost))
    }

    /// Removes stored samples strictly older than `cutoffMs`.
    public mutating func prune(olderThanMs cutoffMs: UInt64) {
        frames.removeAll { $0.timestampMs < cutoffMs }
        packets.removeAll { $0.timestampMs < cutoffMs }
    }

    /// Computes a deterministic `StreamPerfSnapshot` over `[nowMs - windowMs, nowMs]`
    /// (inclusive of `cutoff` and `nowMs`).
    public func computeSnapshot(nowMs: UInt64, windowMs: UInt64 = defaultWindowMs) -> StreamPerfSnapshot {
        guard windowMs > 0 else {
            return StreamPerfSnapshot(
                rttMs: ewmaRttMs,
                encodeMs: ewmaEncodeMs,
                decodeMs: ewmaDecodeMs,
                fps: 0,
                bitrateKbps: 0,
                packetLossPercent: 0,
                cpuUsagePercent: cpuUsagePercent,
                gpuUsagePercent: gpuUsagePercent,
                codec: codec,
                hardwareAccelerated: hardwareAccelerated,
                idleThrottled: idleThrottled
            )
        }

        let cutoff = nowMs > windowMs ? (nowMs - windowMs) : 0
        var frameCount: UInt64 = 0
        var totalBytes: UInt64 = 0
        for sample in frames where sample.timestampMs >= cutoff && sample.timestampMs <= nowMs {
            frameCount += 1
            totalBytes &+= sample.bytes
        }

        var totalReceived: UInt64 = 0
        var totalLost: UInt64 = 0
        for sample in packets where sample.timestampMs >= cutoff && sample.timestampMs <= nowMs {
            totalReceived &+= sample.received
            totalLost &+= sample.lost
        }

        let windowSec = Double(windowMs) / 1000.0
        let fps = Double(frameCount) / windowSec
        let bitrateKbps = (Double(totalBytes) * 8.0) / Double(windowMs)
        let totalPackets = totalReceived &+ totalLost
        let packetLossPercent = totalPackets > 0
            ? (Double(totalLost) * 100.0) / Double(totalPackets)
            : 0.0

        return StreamPerfSnapshot(
            rttMs: ewmaRttMs,
            encodeMs: ewmaEncodeMs,
            decodeMs: ewmaDecodeMs,
            fps: fps,
            bitrateKbps: bitrateKbps,
            packetLossPercent: packetLossPercent,
            cpuUsagePercent: cpuUsagePercent,
            gpuUsagePercent: gpuUsagePercent,
            codec: codec,
            hardwareAccelerated: hardwareAccelerated,
            idleThrottled: idleThrottled
        )
    }

    private static func updateEwma(current: Double?, sample: Double, alpha: Double) -> Double {
        guard let current else { return sample }
        return alpha * sample + (1.0 - alpha) * current
    }
}
