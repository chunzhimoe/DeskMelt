//! The cases of `Packages/DeskMeltKit/Tests/Fixtures/transport/easytier-status.json` (P-easytier-status), run by the
//! Swift `EasyTierStatusFixtureTests` too: both sides parse EasyTier peer/node JSON identically.

use dm_core::easytier::{parse_node_json, parse_peers_json};
use serde_json::Value;

fn fixture() -> Value {
    serde_json::from_str(include_str!(
        "../../../../../Packages/DeskMeltKit/Tests/Fixtures/transport/easytier-status.json"
    ))
    .unwrap()
}

#[test]
fn peer_suites() {
    for suite in fixture()["peers"].as_array().unwrap() {
        let name = suite["name"].as_str().unwrap();
        let bytes = serde_json::to_vec(&suite["json"]).unwrap();
        let status = parse_peers_json(&bytes).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(status.local_ipv4(), suite["localIpv4"].as_str(), "{name}: localIpv4");
        assert_eq!(
            status.local_node.as_ref().and_then(|n| n.cidr.as_deref()),
            suite["localCidr"].as_str(),
            "{name}: localCidr"
        );
        let expected_peers = suite["peers"].as_array().unwrap();
        assert_eq!(status.peers.len(), expected_peers.len(), "{name}: peer count");
        for (got, want) in status.peers.iter().zip(expected_peers.iter()) {
            assert_eq!(got.ipv4, want["ipv4"].as_str().unwrap(), "{name}: ipv4");
            assert_eq!(got.cidr.as_deref(), want["cidr"].as_str(), "{name}: cidr");
            assert_eq!(got.hostname, want["hostname"].as_str().unwrap(), "{name}: hostname");
            assert_eq!(got.cost, want["cost"].as_str().unwrap(), "{name}: cost");
            assert_eq!(got.latency_ms, want["latencyMs"].as_f64(), "{name}: latencyMs");
            assert_eq!(got.loss_rate, want["lossRate"].as_f64(), "{name}: lossRate");
            assert_eq!(got.tunnel_proto.as_deref(), want["tunnelProto"].as_str(), "{name}: tunnelProto");
            assert_eq!(got.nat_type.as_deref(), want["natType"].as_str(), "{name}: natType");
            assert_eq!(got.version.as_deref(), want["version"].as_str(), "{name}: version");
        }
    }
}

#[test]
fn node_suites() {
    for suite in fixture()["nodes"].as_array().unwrap() {
        let name = suite["name"].as_str().unwrap();
        let bytes = serde_json::to_vec(&suite["json"]).unwrap();
        let info = parse_node_json(&bytes).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(info.ipv4.as_deref(), suite["ipv4"].as_str(), "{name}: ipv4");
        assert_eq!(info.cidr.as_deref(), suite["cidr"].as_str(), "{name}: cidr");
        assert_eq!(info.hostname, suite["hostname"].as_str().unwrap(), "{name}: hostname");
        assert_eq!(info.version.as_deref(), suite["version"].as_str(), "{name}: version");
    }
}
