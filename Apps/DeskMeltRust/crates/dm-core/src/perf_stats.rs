//! Real-time streaming performance telemetry aggregator (`DMVideo/StreamPerfStats.swift`).
//!
//! Records only real measured frame, packet, encode/decode, and RTT samples over a rolling time window.
//! Unavailable hardware counters (`cpu_usage_percent`, `gpu_usage_percent`) remain `None` — NEVER fabricated.

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};

/// Real-time performance snapshot for one video stream.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamPerfSnapshot {
    pub rtt_ms: Option<f64>,
    pub encode_ms: Option<f64>,
    pub decode_ms: Option<f64>,
    pub fps: f64,
    pub bitrate_kbps: f64,
    pub packet_loss_percent: f64,
    pub cpu_usage_percent: Option<f64>,
    pub gpu_usage_percent: Option<f64>,
    pub codec: String,
    pub hardware_accelerated: bool,
    pub idle_throttled: bool,
}

#[derive(Clone, Copy, Debug)]
struct FrameSample {
    timestamp_ms: u64,
    bytes: u64,
}

#[derive(Clone, Copy, Debug)]
struct PacketSample {
    timestamp_ms: u64,
    received: u64,
    lost: u64,
}

/// Rolling-window stream telemetry aggregator computing FPS, bitrate, packet loss %, and EWMA latencies.
#[derive(Clone, Debug)]
pub struct PerfStatsAggregator {
    codec: String,
    hardware_accelerated: bool,
    idle_throttled: bool,
    ewma_alpha: f64,
    rtt_ms: Option<f64>,
    encode_ms: Option<f64>,
    decode_ms: Option<f64>,
    cpu_usage_percent: Option<f64>,
    gpu_usage_percent: Option<f64>,
    frames: VecDeque<FrameSample>,
    packets: VecDeque<PacketSample>,
    latest_timestamp_ms: u64,
}

impl Default for PerfStatsAggregator {
    fn default() -> Self {
        Self::new("H264", false)
    }
}

impl PerfStatsAggregator {
    pub fn new(codec: impl Into<String>, hardware_accelerated: bool) -> Self {
        Self::with_alpha(codec, hardware_accelerated, 0.25)
    }

    pub fn with_alpha(codec: impl Into<String>, hardware_accelerated: bool, ewma_alpha: f64) -> Self {
        Self {
            codec: codec.into(),
            hardware_accelerated,
            idle_throttled: false,
            ewma_alpha: ewma_alpha.clamp(0.0, 1.0),
            rtt_ms: None,
            encode_ms: None,
            decode_ms: None,
            cpu_usage_percent: None,
            gpu_usage_percent: None,
            frames: VecDeque::new(),
            packets: VecDeque::new(),
            latest_timestamp_ms: 0,
        }
    }

    pub fn set_codec(&mut self, codec: impl Into<String>, hardware_accelerated: bool) {
        self.codec = codec.into();
        self.hardware_accelerated = hardware_accelerated;
    }

    pub fn set_idle_throttled(&mut self, throttled: bool) {
        self.idle_throttled = throttled;
    }

    pub fn set_system_usage(&mut self, cpu_usage_percent: Option<f64>, gpu_usage_percent: Option<f64>) {
        self.cpu_usage_percent = cpu_usage_percent.filter(|v| v.is_finite() && *v >= 0.0);
        self.gpu_usage_percent = gpu_usage_percent.filter(|v| v.is_finite() && *v >= 0.0);
    }

    fn update_ewma(slot: &mut Option<f64>, sample: f64, alpha: f64) {
        if !sample.is_finite() || sample < 0.0 {
            return;
        }
        *slot = Some(match *slot {
            Some(prev) => prev * (1.0 - alpha) + sample * alpha,
            None => sample,
        });
    }

    pub fn record_rtt(&mut self, rtt_ms: f64) {
        Self::update_ewma(&mut self.rtt_ms, rtt_ms, self.ewma_alpha);
    }

    pub fn record_encode(&mut self, encode_ms: f64) {
        Self::update_ewma(&mut self.encode_ms, encode_ms, self.ewma_alpha);
    }

    pub fn record_decode(&mut self, decode_ms: f64) {
        Self::update_ewma(&mut self.decode_ms, decode_ms, self.ewma_alpha);
    }

    pub fn record_frame(&mut self, timestamp_ms: u64, bytes: u64) {
        self.latest_timestamp_ms = self.latest_timestamp_ms.max(timestamp_ms);
        self.frames.push_back(FrameSample { timestamp_ms, bytes });
    }

    pub fn record_packets(&mut self, timestamp_ms: u64, received: u64, lost: u64) {
        self.latest_timestamp_ms = self.latest_timestamp_ms.max(timestamp_ms);
        self.packets.push_back(PacketSample {
            timestamp_ms,
            received,
            lost,
        });
    }

    // parity: P-perf-stats
    /// Computes the rolling-window snapshot over `[now_ms - window_ms, now_ms]` inclusive.
    pub fn compute_snapshot(&mut self, now_ms: u64, window_ms: u64) -> StreamPerfSnapshot {
        let effective_window_ms = window_ms.max(1);
        let cutoff = now_ms.saturating_sub(effective_window_ms);

        while self.frames.front().is_some_and(|s| s.timestamp_ms < cutoff) {
            self.frames.pop_front();
        }
        while self.packets.front().is_some_and(|s| s.timestamp_ms < cutoff) {
            self.packets.pop_front();
        }

        let mut frame_count = 0u64;
        let mut total_bytes = 0u64;
        for f in self.frames.iter().filter(|f| f.timestamp_ms <= now_ms) {
            frame_count += 1;
            total_bytes = total_bytes.saturating_add(f.bytes);
        }

        let window_sec = effective_window_ms as f64 / 1000.0;
        let fps = frame_count as f64 / window_sec;
        let bitrate_kbps = (total_bytes as f64 * 8.0) / (effective_window_ms as f64);

        let mut total_received = 0u64;
        let mut total_lost = 0u64;
        for p in self.packets.iter().filter(|p| p.timestamp_ms <= now_ms) {
            total_received = total_received.saturating_add(p.received);
            total_lost = total_lost.saturating_add(p.lost);
        }
        let total_packets = total_received.saturating_add(total_lost);
        let packet_loss_percent = if total_packets == 0 {
            0.0
        } else {
            (total_lost as f64 * 100.0) / (total_packets as f64)
        };

        StreamPerfSnapshot {
            rtt_ms: self.rtt_ms,
            encode_ms: self.encode_ms,
            decode_ms: self.decode_ms,
            fps,
            bitrate_kbps,
            packet_loss_percent,
            cpu_usage_percent: self.cpu_usage_percent,
            gpu_usage_percent: self.gpu_usage_percent,
            codec: self.codec.clone(),
            hardware_accelerated: self.hardware_accelerated,
            idle_throttled: self.idle_throttled,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aggregates_rolling_fps_bitrate_loss_and_ewma() {
        let mut agg = PerfStatsAggregator::new("HEVC", true);
        agg.record_rtt(10.0);
        agg.record_rtt(14.0);
        agg.record_encode(4.0);
        agg.record_decode(2.0);
        for i in 0..30 {
            agg.record_frame(1000 + i * 33, 10_000);
        }
        agg.record_packets(1500, 98, 2);
        agg.set_idle_throttled(false);

        let snap = agg.compute_snapshot(2000, 1000);
        assert_eq!(snap.fps, 30.0);
        assert!((snap.bitrate_kbps - 2400.0).abs() < 1e-6);
        assert!((snap.packet_loss_percent - 2.0).abs() < 1e-6);
        assert!((snap.rtt_ms.unwrap() - 11.0).abs() < 1e-6);
        assert_eq!(snap.encode_ms, Some(4.0));
        assert_eq!(snap.decode_ms, Some(2.0));
        assert_eq!(snap.cpu_usage_percent, None);
        assert_eq!(snap.gpu_usage_percent, None);
        assert!(snap.hardware_accelerated);
    }
}
