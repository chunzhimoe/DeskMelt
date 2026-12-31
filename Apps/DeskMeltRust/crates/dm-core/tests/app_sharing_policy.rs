//! Shared fixture tests for `P-app-sharing-policy`
//! (`Packages/DeskMeltKit/Tests/Fixtures/transport/app-sharing-policy.json`), run by Swift and Rust alike.

use dm_core::app_sharing_policy::{AppSharingPolicy, is_valid_app_identifier};
use dm_core::device_permissions::DevicePermissions;
use serde_json::Value;

fn fixture() -> Value {
    serde_json::from_str(include_str!(
        "../../../../../Packages/DeskMeltKit/Tests/Fixtures/transport/app-sharing-policy.json"
    ))
    .unwrap()
}

#[test]
fn valid_identifiers() {
    for case in fixture()["validIdentifiers"].as_array().unwrap() {
        let app_id = case["appId"].as_str().unwrap();
        let valid = case["valid"].as_bool().unwrap();
        assert_eq!(is_valid_app_identifier(app_id), valid, "appId={app_id:?}");
    }
}

#[test]
fn sharing_policy_cases() {
    for case in fixture()["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let policy: AppSharingPolicy = serde_json::from_value(case["policy"].clone()).unwrap();
        let permissions: DevicePermissions = serde_json::from_value(case["permissions"].clone()).unwrap();
        let device_id = case["deviceId"].as_str();

        for check in case["checks"].as_array().unwrap() {
            let app_id = check["appId"].as_str().unwrap();
            let app_allowed = check["appAllowed"].as_bool().unwrap();
            let launch_allowed = check["launchAllowed"].as_bool().unwrap();
            assert_eq!(
                policy.is_app_allowed(app_id, device_id, &permissions),
                app_allowed,
                "{name}: is_app_allowed({app_id:?})"
            );
            assert_eq!(
                policy.is_launch_allowed(app_id, device_id, &permissions),
                launch_allowed,
                "{name}: is_launch_allowed({app_id:?})"
            );
        }
    }
}
