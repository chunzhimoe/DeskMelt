//! Cross-language parity test for `P-input-isolation` against Swift's shared fixture
//! `Packages/DeskMeltKit/Tests/Fixtures/input/input-isolation.json`.

use dm_core::device_permissions::DeviceInputMode;
use dm_core::input_isolation::{
    AppInputSupportTier, InputDispatchDecision, InputEventCategory, LocalActivityGuard,
    classify_app_compatibility, decide_input_dispatch,
};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Fixture {
    classification_cases: Vec<ClassificationCase>,
    dispatch_cases: Vec<DispatchCase>,
    local_activity_guard_scenarios: Vec<GuardScenario>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClassificationCase {
    name: String,
    app_identifier: String,
    window_class: Option<String>,
    is_elevated: bool,
    expected: AppInputSupportTier,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DispatchCase {
    name: String,
    mode: DeviceInputMode,
    event: InputEventCategory,
    tier: AppInputSupportTier,
    local_user_active: bool,
    expected: InputDispatchDecision,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GuardScenario {
    name: String,
    yield_window_ms: u64,
    self_injection_tolerance_ms: u64,
    steps: Vec<GuardStep>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GuardStep {
    action: String,
    last_input_ms: Option<u64>,
    now_ms: u64,
    expected_active: Option<bool>,
}

#[test]
fn shared_input_isolation_fixture() {
    let raw = include_str!("../../../../../Packages/DeskMeltKit/Tests/Fixtures/input/input-isolation.json");
    let fixture: Fixture = serde_json::from_str(raw).expect("valid input-isolation.json");

    assert!(!fixture.classification_cases.is_empty());
    for case in &fixture.classification_cases {
        let got = classify_app_compatibility(
            &case.app_identifier,
            case.window_class.as_deref(),
            case.is_elevated,
        );
        assert_eq!(got, case.expected, "classification case '{}'", case.name);
    }

    assert!(!fixture.dispatch_cases.is_empty());
    for case in &fixture.dispatch_cases {
        let got = decide_input_dispatch(case.mode, case.event, case.tier, case.local_user_active);
        assert_eq!(got, case.expected, "dispatch case '{}'", case.name);
        if case.mode == DeviceInputMode::Background {
            assert_ne!(
                got,
                InputDispatchDecision::ExecuteCompatibleGlobal,
                "zero silent downgrade violated in '{}'",
                case.name
            );
        }
    }

    assert!(!fixture.local_activity_guard_scenarios.is_empty());
    for scenario in &fixture.local_activity_guard_scenarios {
        let mut guard = LocalActivityGuard::new(
            scenario.yield_window_ms,
            scenario.self_injection_tolerance_ms,
        );
        for (idx, step) in scenario.steps.iter().enumerate() {
            match step.action.as_str() {
                "observe_system_input" => {
                    let active = guard.observe_os_last_input(step.last_input_ms.unwrap_or(0), step.now_ms);
                    if let Some(expected) = step.expected_active {
                        assert_eq!(active, expected, "scenario '{}' step {}", scenario.name, idx);
                    }
                }
                "record_self_injection" => {
                    guard.note_self_injected(step.now_ms);
                }
                "record_local_activity" => {
                    guard.record_local_activity(step.now_ms);
                }
                "check_active" => {
                    let active = guard.is_local_user_active(step.now_ms);
                    if let Some(expected) = step.expected_active {
                        assert_eq!(active, expected, "scenario '{}' step {}", scenario.name, idx);
                    }
                }
                other => panic!("unknown step action '{other}'"),
            }
        }
    }
}
