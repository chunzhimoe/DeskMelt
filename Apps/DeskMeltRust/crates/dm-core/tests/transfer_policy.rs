//! Cross-language parity test for `P-transfer-resume` against Swift's shared fixture
//! `Packages/DeskMeltKit/Tests/Fixtures/transfer/transfer-policy.json`.

use std::collections::HashSet;

use dm_core::transfer_policy::{FileConflictPolicy, TransferCheckpoint, resolve_conflict_filename};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Fixture {
    conflict_cases: Vec<ConflictCase>,
    checkpoint_cases: Vec<CheckpointCase>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConflictCase {
    name: String,
    filename: String,
    existing: Vec<String>,
    policy: FileConflictPolicy,
    expected: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CheckpointCase {
    name: String,
    transfer_id: u32,
    relative_path: String,
    total_bytes: u64,
    received_bytes: u64,
    expected_total_bytes: u64,
    expected_part_filename: String,
    expected_can_resume: bool,
}

#[test]
fn shared_transfer_policy_fixture() {
    let raw = include_str!("../../../../../Packages/DeskMeltKit/Tests/Fixtures/transfer/transfer-policy.json");
    let fixture: Fixture = serde_json::from_str(raw).expect("valid transfer-policy.json");

    assert!(!fixture.conflict_cases.is_empty());
    for case in &fixture.conflict_cases {
        let existing: HashSet<String> = case.existing.iter().cloned().collect();
        let got = resolve_conflict_filename(&case.filename, &existing, case.policy);
        assert_eq!(got, case.expected, "conflict case '{}'", case.name);
    }

    assert!(!fixture.checkpoint_cases.is_empty());
    for case in &fixture.checkpoint_cases {
        let cp = TransferCheckpoint {
            transfer_id: case.transfer_id,
            relative_path: case.relative_path.clone(),
            total_bytes: case.total_bytes,
            received_bytes: case.received_bytes,
        };
        assert_eq!(
            TransferCheckpoint::part_filename(&cp.relative_path),
            case.expected_part_filename,
            "part filename '{}'",
            case.name
        );
        assert_eq!(
            cp.can_resume(case.expected_total_bytes),
            case.expected_can_resume,
            "can_resume '{}'",
            case.name
        );
    }
}
