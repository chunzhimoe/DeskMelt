//! Shared RBAC permission fixture tests (`Packages/DeskMeltKit/Tests/Fixtures/transport/device-permissions.json`,
//! `P-device-permissions`), run by Swift `DMTransportTests` and Rust `dm-core`.

use dm_core::device_permissions::{DeviceAction, DevicePermissions};
use serde_json::Value;

fn fixture() -> Value {
    serde_json::from_str(include_str!(
        "../../../../../Packages/DeskMeltKit/Tests/Fixtures/transport/device-permissions.json"
    ))
    .unwrap()
}

#[test]
fn permission_cases() {
    for case in fixture()["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let perms: DevicePermissions = serde_json::from_value(case["permissions"].clone()).unwrap();
        let actions = case["actions"].as_object().unwrap();

        for (action_name, action) in [
            ("view", DeviceAction::View),
            ("launch", DeviceAction::Launch),
            ("control", DeviceAction::Control),
            ("file_transfer", DeviceAction::FileTransfer),
            ("clipboard", DeviceAction::Clipboard),
            ("audio", DeviceAction::Audio),
        ] {
            let expected = actions[action_name].as_bool().unwrap();
            assert_eq!(perms.permits_action(action), expected, "{name}: action={action_name}");
        }

        for app in case["apps"].as_array().unwrap() {
            let app_id = app["appId"].as_str().unwrap();
            let expected = app["allowed"].as_bool().unwrap();
            assert_eq!(perms.permits_app(app_id), expected, "{name}: app={app_id}");
        }
    }
}
