//! The cases of `Packages/DeskMeltKit/Tests/Fixtures/transport/network-policy.json` (P-network-policy), run by the
//! Swift `NetworkPolicyFixtureTests` too: both servers evaluate CIDRs and all four network access modes identically.

use std::net::IpAddr;
use std::str::FromStr;

use dm_core::network_policy::{Cidr, NetworkAccessMode, NetworkPolicy};
use serde_json::Value;

fn fixture() -> Value {
    serde_json::from_str(include_str!(
        "../../../../../Packages/DeskMeltKit/Tests/Fixtures/transport/network-policy.json"
    ))
    .unwrap()
}

fn string_list(value: &Value) -> Vec<String> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item.as_str().unwrap().to_string())
        .collect()
}

#[test]
fn cidr_parse_cases() {
    for case in fixture()["cidrParse"].as_array().unwrap() {
        let input = case["input"].as_str().unwrap();
        let valid = case["valid"].as_bool().unwrap();
        assert_eq!(Cidr::parse(input).is_ok(), valid, "cidrParse input={input:?}");
    }
}

#[test]
fn policy_cases() {
    for group in fixture()["policies"].as_array().unwrap() {
        let name = group["name"].as_str().unwrap();
        let mode = NetworkAccessMode::from_str(group["mode"].as_str().unwrap()).unwrap();
        let allowed_cidrs = string_list(&group["allowedCidrs"]);
        let dynamic_cidrs: Vec<Cidr> = string_list(&group["dynamicEasyTierCidrs"])
            .iter()
            .map(|raw| Cidr::parse(raw).unwrap())
            .collect();
        let allow_tailscale_alongside = group["allowTailscaleAlongside"].as_bool().unwrap();
        let policy = NetworkPolicy::from_strings(mode, &allowed_cidrs, dynamic_cidrs, allow_tailscale_alongside);

        for case in group["cases"].as_array().unwrap() {
            let ip_text = case["ip"].as_str().unwrap();
            let ip: IpAddr = ip_text.parse().unwrap();
            let expected = case["allowed"].as_bool().unwrap();
            assert_eq!(policy.is_allowed(ip), expected, "{name}: ip={ip_text}");
        }
    }
}
