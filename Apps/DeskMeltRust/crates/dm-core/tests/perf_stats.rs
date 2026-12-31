//! Cross-language parity test for `P-perf-stats` against Swift's shared fixture
//! `Packages/DeskMeltKit/Tests/Fixtures/video/perf-stats.json`.

use dm_core::perf_stats::{PerfStatsAggregator, StreamPerfSnapshot};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Fixture {
    scenarios: Vec<Scenario>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FrameInput {
    timestamp_ms: u64,
    bytes: u64,
    encode_ms: Option<f64>,
    decode_ms: Option<f64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PacketInput {
    timestamp_ms: u64,
    received: u64,
    lost: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Scenario {
    name: String,
    codec: String,
    hardware_accelerated: bool,
    idle_throttled: bool,
    ewma_alpha: f64,
    cpu_usage_percent: Option<f64>,
    gpu_usage_percent: Option<f64>,
    rtts_ms: Vec<f64>,
    frames: Vec<FrameInput>,
    packets: Vec<PacketInput>,
    now_ms: u64,
    window_ms: u64,
    expected: StreamPerfSnapshot,
}

fn assert_opt_approx(got: Option<f64>, expected: Option<f64>, label: &str) {
    match (got, expected) {
        (None, None) => {}
        (Some(a), Some(b)) => assert!((a - b).abs() < 1e-6, "{label}: got {a}, expected {b}"),
        other => panic!("{label}: mismatch {other:?}"),
    }
}

#[test]
fn shared_perf_stats_fixture() {
    let raw = include_str!("../../../../../Packages/DeskMeltKit/Tests/Fixtures/video/perf-stats.json");
    let fixture: Fixture = serde_json::from_str(raw).expect("valid perf-stats.json");

    assert!(!fixture.scenarios.is_empty());
    for s in &fixture.scenarios {
        let mut agg = PerfStatsAggregator::with_alpha(&s.codec, s.hardware_accelerated, s.ewma_alpha);
        agg.set_idle_throttled(s.idle_throttled);
        agg.set_system_usage(s.cpu_usage_percent, s.gpu_usage_percent);
        for &rtt in &s.rtts_ms {
            agg.record_rtt(rtt);
        }
        for f in &s.frames {
            agg.record_frame(f.timestamp_ms, f.bytes);
            if let Some(enc) = f.encode_ms {
                agg.record_encode(enc);
            }
            if let Some(dec) = f.decode_ms {
                agg.record_decode(dec);
            }
        }
        for p in &s.packets {
            agg.record_packets(p.timestamp_ms, p.received, p.lost);
        }

        let got = agg.compute_snapshot(s.now_ms, s.window_ms);
        assert_opt_approx(got.rtt_ms, s.expected.rtt_ms, &format!("{} rtt_ms", s.name));
        assert_opt_approx(got.encode_ms, s.expected.encode_ms, &format!("{} encode_ms", s.name));
        assert_opt_approx(got.decode_ms, s.expected.decode_ms, &format!("{} decode_ms", s.name));
        assert!((got.fps - s.expected.fps).abs() < 1e-6, "{} fps: {} vs {}", s.name, got.fps, s.expected.fps);
        assert!(
            (got.bitrate_kbps - s.expected.bitrate_kbps).abs() < 1e-6,
            "{} bitrate_kbps: {} vs {}",
            s.name,
            got.bitrate_kbps,
            s.expected.bitrate_kbps
        );
        assert!(
            (got.packet_loss_percent - s.expected.packet_loss_percent).abs() < 1e-6,
            "{} packet_loss_percent: {} vs {}",
            s.name,
            got.packet_loss_percent,
            s.expected.packet_loss_percent
        );
        assert_opt_approx(got.cpu_usage_percent, s.expected.cpu_usage_percent, &format!("{} cpu", s.name));
        assert_opt_approx(got.gpu_usage_percent, s.expected.gpu_usage_percent, &format!("{} gpu", s.name));
        assert_eq!(got.codec, s.expected.codec, "{} codec", s.name);
        assert_eq!(got.hardware_accelerated, s.expected.hardware_accelerated, "{} hw", s.name);
        assert_eq!(got.idle_throttled, s.expected.idle_throttled, "{} idle", s.name);
    }
}
