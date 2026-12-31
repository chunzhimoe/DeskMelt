import DMVideo
import Foundation
import Testing

/// Verifies `P-perf-stats` against `Tests/Fixtures/video/perf-stats.json`, shared with
/// `Apps/DeskMeltRust/crates/dm-core/src/perf_stats.rs`.
@Suite struct StreamPerfStatsFixtureTests {
    private struct Fixture: Decodable {
        let scenarios: [Scenario]
    }

    private struct Scenario: Decodable {
        let name: String
        let codec: String
        let hardwareAccelerated: Bool
        let idleThrottled: Bool
        let ewmaAlpha: Double
        let cpuUsagePercent: Double?
        let gpuUsagePercent: Double?
        let rttsMs: [Double]
        let frames: [FrameEntry]
        let packets: [PacketEntry]
        let nowMs: UInt64
        let windowMs: UInt64
        let expected: StreamPerfSnapshot
    }

    private struct FrameEntry: Decodable {
        let timestampMs: UInt64
        let bytes: UInt64
        let encodeMs: Double?
        let decodeMs: Double?
    }

    private struct PacketEntry: Decodable {
        let timestampMs: UInt64
        let received: UInt64
        let lost: UInt64
    }

    private func approxEqual(_ a: Double?, _ b: Double?, eps: Double = 1e-6) -> Bool {
        switch (a, b) {
        case (nil, nil): true
        case let (x?, y?): abs(x - y) <= eps
        default: false
        }
    }

    @Test func perfStatsAggregatorMatchesSharedFixture() throws {
        let url = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent()
            .appending(path: "Fixtures/video/perf-stats.json")
        let fixture = try JSONDecoder().decode(Fixture.self, from: Data(contentsOf: url))
        #expect(fixture.scenarios.count >= 3)

        for scenario in fixture.scenarios {
            var agg = PerfStatsAggregator(
                codec: scenario.codec,
                hardwareAccelerated: scenario.hardwareAccelerated,
                idleThrottled: scenario.idleThrottled,
                ewmaAlpha: scenario.ewmaAlpha
            )
            agg.cpuUsagePercent = scenario.cpuUsagePercent
            agg.gpuUsagePercent = scenario.gpuUsagePercent
            for rtt in scenario.rttsMs { agg.recordRtt(ms: rtt) }
            for frame in scenario.frames {
                agg.recordFrame(timestampMs: frame.timestampMs, bytes: frame.bytes, encodeMs: frame.encodeMs, decodeMs: frame.decodeMs)
            }
            for packet in scenario.packets {
                agg.recordPacketOutcome(timestampMs: packet.timestampMs, received: packet.received, lost: packet.lost)
            }

            let actual = agg.computeSnapshot(nowMs: scenario.nowMs, windowMs: scenario.windowMs)
            #expect(approxEqual(actual.rttMs, scenario.expected.rttMs), "\(scenario.name) rttMs")
            #expect(approxEqual(actual.encodeMs, scenario.expected.encodeMs), "\(scenario.name) encodeMs")
            #expect(approxEqual(actual.decodeMs, scenario.expected.decodeMs), "\(scenario.name) decodeMs")
            #expect(approxEqual(actual.fps, scenario.expected.fps), "\(scenario.name) fps")
            #expect(approxEqual(actual.bitrateKbps, scenario.expected.bitrateKbps), "\(scenario.name) bitrateKbps")
            #expect(approxEqual(actual.packetLossPercent, scenario.expected.packetLossPercent), "\(scenario.name) packetLossPercent")
            #expect(approxEqual(actual.cpuUsagePercent, scenario.expected.cpuUsagePercent), "\(scenario.name) cpuUsagePercent")
            #expect(approxEqual(actual.gpuUsagePercent, scenario.expected.gpuUsagePercent), "\(scenario.name) gpuUsagePercent")
            #expect(actual.codec == scenario.expected.codec, "\(scenario.name) codec")
            #expect(actual.hardwareAccelerated == scenario.expected.hardwareAccelerated, "\(scenario.name) hardwareAccelerated")
            #expect(actual.idleThrottled == scenario.expected.idleThrottled, "\(scenario.name) idleThrottled")
        }
    }
}
