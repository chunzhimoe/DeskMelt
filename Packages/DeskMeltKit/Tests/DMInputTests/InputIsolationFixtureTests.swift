import Foundation
import Testing
import DMInput

/// Verifies `P-input-isolation` against `Tests/Fixtures/input/input-isolation.json`, shared with
/// `Apps/DeskMeltRust/crates/dm-core/src/input_isolation.rs`.
@Suite struct InputIsolationFixtureTests {
    private struct Fixture: Decodable {
        let classificationCases: [ClassificationCase]
        let dispatchCases: [DispatchCase]
        let localActivityGuardScenarios: [GuardScenario]
    }

    private struct ClassificationCase: Decodable {
        let name: String
        let appIdentifier: String
        let windowClass: String?
        let isElevated: Bool
        let expected: AppInputSupportTier
    }

    private struct DispatchCase: Decodable {
        let name: String
        let mode: DeviceInputMode
        let event: InputEventCategory
        let tier: AppInputSupportTier
        let localUserActive: Bool
        let expected: InputDispatchDecision
    }

    private struct GuardScenario: Decodable {
        let name: String
        let yieldWindowMs: UInt64
        let selfInjectionToleranceMs: UInt64
        let steps: [GuardStep]
    }

    private struct GuardStep: Decodable {
        let action: String
        let lastInputMs: UInt64?
        let nowMs: UInt64
        let expectedActive: Bool?
    }

    private func loadFixture() throws -> Fixture {
        let url = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent()
            .appending(path: "Fixtures/input/input-isolation.json")
        return try JSONDecoder().decode(Fixture.self, from: Data(contentsOf: url))
    }

    @Test func classificationMatchesSharedFixture() throws {
        let fixture = try loadFixture()
        #expect(fixture.classificationCases.count >= 20)
        for item in fixture.classificationCases {
            let actual = InputIsolationPolicy.classifyAppCompatibility(
                appIdentifier: item.appIdentifier,
                windowClass: item.windowClass,
                isElevated: item.isElevated
            )
            #expect(actual == item.expected, "\(item.name)")
        }
    }

    @Test func dispatchMatrixMatchesSharedFixtureAndNeverSilentlyDowngrades() throws {
        let fixture = try loadFixture()
        #expect(fixture.dispatchCases.count >= 15)
        for item in fixture.dispatchCases {
            let actual = InputIsolationPolicy.decideInputDispatch(
                mode: item.mode,
                event: item.event,
                tier: item.tier,
                localUserActive: item.localUserActive
            )
            #expect(actual == item.expected, "\(item.name)")
        }

        // Exhaustive invariant: background mode NEVER returns executeCompatibleGlobal.
        for event in InputEventCategory.allCases {
            for tier in AppInputSupportTier.allCases {
                for localActive in [false, true] {
                    let decision = InputIsolationPolicy.decideInputDispatch(
                        mode: .background,
                        event: event,
                        tier: tier,
                        localUserActive: localActive
                    )
                    #expect(decision != .executeCompatibleGlobal, "background must never silently degrade for \(event) / \(tier)")
                }
            }
        }
    }

    @Test func localActivityGuardMatchesSharedFixture() throws {
        let fixture = try loadFixture()
        #expect(!fixture.localActivityGuardScenarios.isEmpty)
        for scenario in fixture.localActivityGuardScenarios {
            var guardState = LocalActivityGuard(
                yieldWindowMs: scenario.yieldWindowMs,
                selfInjectionToleranceMs: scenario.selfInjectionToleranceMs
            )
            for (index, step) in scenario.steps.enumerated() {
                switch step.action {
                case "record_self_injection":
                    guardState.recordSelfInjection(atMs: step.nowMs)
                case "record_local_activity":
                    guardState.recordLocalActivity(atMs: step.nowMs)
                case "observe_system_input":
                    let lastInput = try #require(step.lastInputMs)
                    let active = guardState.observeSystemInput(lastInputMs: lastInput, nowMs: step.nowMs)
                    if let expected = step.expectedActive {
                        #expect(active == expected, "\(scenario.name) step \(index)")
                    }
                case "check_active":
                    let active = guardState.isLocalUserActive(atMs: step.nowMs)
                    if let expected = step.expectedActive {
                        #expect(active == expected, "\(scenario.name) step \(index)")
                    }
                default:
                    Issue.record("Unknown step action: \(step.action)")
                }
            }
        }
    }
}
