//! Persistent opaque launch keys. Shortcuts carry only the UUID, not credentials or transient window IDs.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Target {
    pub key: Uuid,
    pub server_id: String,
    pub bundle_id: String,
    pub name: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Store {
    version: u32,
    targets: Vec<Target>,
}

impl Default for Store {
    fn default() -> Self {
        Self { version: 1, targets: Vec::new() }
    }
}

impl Store {
    pub fn from_json(json: &str) -> Self {
        let Ok(store) = serde_json::from_str::<Self>(json) else { return Self::default() };
        let mut keys = std::collections::HashSet::new();
        let mut identities = std::collections::HashSet::new();
        if store.version != 1
            || store.targets.iter().any(|t| {
                t.server_id.is_empty()
                    || t.bundle_id.is_empty()
                    || !keys.insert(t.key)
                    || !identities.insert((&t.server_id, &t.bundle_id))
            })
        {
            return Self::default();
        }
        store
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("launcher JSON")
    }

    pub fn target(&self, key: Uuid) -> Option<&Target> {
        self.targets.iter().find(|t| t.key == key)
    }

    pub fn find_by_app(&self, server_id: &str, bundle_id: &str) -> Option<&Target> {
        self.targets
            .iter()
            .find(|t| t.server_id == server_id && t.bundle_id == bundle_id)
    }

    pub fn register(&mut self, server_id: &str, bundle_id: &str, name: &str) -> Option<&Target> {
        if server_id.is_empty() || bundle_id.is_empty() {
            return None;
        }
        let index = self.targets.iter().position(|t| t.server_id == server_id && t.bundle_id == bundle_id);
        let index = index.unwrap_or_else(|| {
            self.targets.push(Target {
                key: Uuid::new_v4(),
                server_id: server_id.into(),
                bundle_id: bundle_id.into(),
                name: name.into(),
            });
            self.targets.len() - 1
        });
        self.targets[index].name = name.into();
        Some(&self.targets[index])
    }

    /// The platform removes only these targets' cached icons after saving the updated metadata.
    pub fn forget(&mut self, server_id: &str) -> Vec<Uuid> {
        let mut removed = Vec::new();
        self.targets.retain(|target| {
            if target.server_id == server_id {
                removed.push(target.key);
                false
            } else {
                true
            }
        });
        removed
    }
}

/// Quotes one Windows command-line argument using the inverse of CommandLineToArgvW.
pub fn quote_argument(value: &str) -> String {
    let mut result = String::from("\"");
    let mut slashes = 0;
    for c in value.chars() {
        if c == '\\' {
            slashes += 1;
            continue;
        }
        result.extend(std::iter::repeat_n('\\', slashes * if c == '"' { 2 } else { 1 }));
        if c == '"' {
            result.push('\\');
        }
        slashes = 0;
        result.push(c);
    }
    result.extend(std::iter::repeat_n('\\', slashes * 2));
    result.push('"');
    result
}

pub fn relaunch_command(exe: &str, key: Uuid) -> String {
    format!("{} --launch-app {key}", quote_argument(exe))
}

/// Default timeout (15 seconds) for silent `--launch-app` connection + window creation.
pub const DEFAULT_LAUNCH_TIMEOUT_MS: u64 = 15_000;

/// Why a silent `--launch-app` invocation failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SilentLaunchFailure {
    ShortcutNotFound,
    ServerNotSaved,
    MissingCredentials,
    ConnectionFailed(String),
    LaunchFailed(String),
    TimedOut,
}

/// Lifecycle phase of an in-flight silent `--launch-app` request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SilentLaunchPhase {
    Connecting,
    AwaitingWindow,
    Completed,
    Failed(SilentLaunchFailure),
}

/// A single in-flight silent remote application launch triggered by a local shortcut.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SilentLaunch {
    pub key: Uuid,
    pub server_id: u32,
    pub host_key: String,
    pub server_name: String,
    pub bundle_id: String,
    pub app_name: String,
    pub started_at_ms: u64,
    pub timeout_ms: u64,
    pub phase: SilentLaunchPhase,
    pub launch_requested: bool,
}

impl SilentLaunch {
    pub fn new(
        key: Uuid,
        server_id: u32,
        host_key: impl Into<String>,
        server_name: impl Into<String>,
        bundle_id: impl Into<String>,
        app_name: impl Into<String>,
        started_at_ms: u64,
    ) -> Self {
        Self {
            key,
            server_id,
            host_key: host_key.into(),
            server_name: server_name.into(),
            bundle_id: bundle_id.into(),
            app_name: app_name.into(),
            started_at_ms,
            timeout_ms: DEFAULT_LAUNCH_TIMEOUT_MS,
            phase: SilentLaunchPhase::Connecting,
            launch_requested: false,
        }
    }
}

/// Platform side-effects emitted by [`SilentLaunchTracker`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SilentLaunchAction {
    AttachExistingWindow {
        server_id: u32,
        window_id: u32,
    },
    SendLaunch {
        server_id: u32,
        bundle_id: String,
    },
    Complete {
        key: Uuid,
    },
    Fail {
        key: Uuid,
        app_name: String,
        server_name: String,
        failure: SilentLaunchFailure,
    },
}

/// Cross-platform state machine coordinating silent `--launch-app <uuid>` flows without popping up the management UI.
#[derive(Clone, Debug, Default)]
pub struct SilentLaunchTracker {
    pending: Vec<SilentLaunch>,
}

impl SilentLaunchTracker {
    /// Registers a new silent launch; repeated triggers for the same key are coalesced.
    pub fn start(&mut self, launch: SilentLaunch) -> bool {
        if self.pending.iter().any(|item| item.key == launch.key) {
            return false;
        }
        self.pending.push(launch);
        true
    }

    pub fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    pub fn pending(&self) -> &[SilentLaunch] {
        &self.pending
    }

    /// Called once `server_id` is connected (and its initial window list is available).
    /// Attaches directly to an already-open authorized window if present; otherwise sends `LaunchApp`.
    pub fn on_connected(&mut self, server_id: u32, existing_windows: &[(u32, Option<&str>)]) -> Vec<SilentLaunchAction> {
        let mut actions = Vec::new();
        for item in &mut self.pending {
            if item.server_id != server_id || item.launch_requested {
                continue;
            }
            item.launch_requested = true;
            item.phase = SilentLaunchPhase::AwaitingWindow;
            if let Some((window_id, _)) = existing_windows
                .iter()
                .find(|(_, bid)| bid.is_some_and(|b| b.eq_ignore_ascii_case(&item.bundle_id)))
            {
                actions.push(SilentLaunchAction::AttachExistingWindow {
                    server_id,
                    window_id: *window_id,
                });
            } else {
                actions.push(SilentLaunchAction::SendLaunch {
                    server_id,
                    bundle_id: item.bundle_id.clone(),
                });
            }
        }
        actions
    }

    /// Marks matching silent launches complete once a viewer window for `(server_id, bundle_id)` opens.
    pub fn on_window_opened(&mut self, server_id: u32, bundle_id: Option<&str>) -> Vec<SilentLaunchAction> {
        let mut actions = Vec::new();
        self.pending.retain(|item| {
            if item.server_id != server_id {
                return true;
            }
            let matches = match bundle_id {
                Some(bid) => bid.eq_ignore_ascii_case(&item.bundle_id),
                None => item.phase == SilentLaunchPhase::AwaitingWindow,
            };
            if matches {
                actions.push(SilentLaunchAction::Complete { key: item.key });
                false
            } else {
                true
            }
        });
        actions
    }

    /// Fails all pending launches targeting `server_id` when its connection fails or closes before opening.
    pub fn on_connection_failed(&mut self, server_id: u32, reason: &str) -> Vec<SilentLaunchAction> {
        let mut actions = Vec::new();
        self.pending.retain(|item| {
            if item.server_id == server_id {
                actions.push(SilentLaunchAction::Fail {
                    key: item.key,
                    app_name: item.app_name.clone(),
                    server_name: item.server_name.clone(),
                    failure: SilentLaunchFailure::ConnectionFailed(reason.to_string()),
                });
                false
            } else {
                true
            }
        });
        actions
    }

    /// Fails pending launches awaiting a remote window on `server_id` when the server rejects the launch.
    pub fn on_launch_error(&mut self, server_id: u32, reason: &str) -> Vec<SilentLaunchAction> {
        let mut actions = Vec::new();
        self.pending.retain(|item| {
            if item.server_id == server_id && item.phase == SilentLaunchPhase::AwaitingWindow {
                actions.push(SilentLaunchAction::Fail {
                    key: item.key,
                    app_name: item.app_name.clone(),
                    server_name: item.server_name.clone(),
                    failure: SilentLaunchFailure::LaunchFailed(reason.to_string()),
                });
                false
            } else {
                true
            }
        });
        actions
    }

    /// Fails any pending silent launches whose deadline has elapsed.
    pub fn poll_timeouts(&mut self, now_ms: u64) -> Vec<SilentLaunchAction> {
        let mut actions = Vec::new();
        self.pending.retain(|item| {
            if now_ms.saturating_sub(item.started_at_ms) >= item.timeout_ms {
                actions.push(SilentLaunchAction::Fail {
                    key: item.key,
                    app_name: item.app_name.clone(),
                    server_name: item.server_name.clone(),
                    failure: SilentLaunchFailure::TimedOut,
                });
                false
            } else {
                true
            }
        });
        actions
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_keys_survive_rename_round_trip_and_separate_servers() {
        let mut store = Store::default();
        let a = store.register("mac:47800", "app.note", "メモ").unwrap().key;
        assert_eq!(store.register("mac:47800", "app.note", "Notes").unwrap().key, a);
        let b = store.register("pc:47800", "app.note", "Notes").unwrap().key;
        assert_ne!(a, b);
        let c = store.register("mac:47801", "app.note", "Notes").unwrap().key;
        assert_ne!(a, c);
        let mut loaded = Store::from_json(&store.to_json());
        assert_eq!(loaded.target(a).unwrap().name, "Notes");
        assert_eq!(loaded.forget("mac:47800"), [a]);
        assert!(loaded.forget("mac:47800").is_empty());
        assert!(loaded.target(a).is_none());
        assert!(loaded.target(b).is_some());
        assert!(loaded.register("mac:47800", "", "Unknown").is_none());
    }

    #[test]
    fn malformed_unknown_version_and_duplicate_documents_are_empty() {
        for json in ["broken", r#"{"version":2,"targets":[]}"#] {
            assert_eq!(Store::from_json(json).targets.len(), 0);
        }
        let mut store = Store::default();
        let target = store.register("pc:1", "app", "App").unwrap().clone();
        store.targets.push(target);
        assert!(Store::from_json(&store.to_json()).targets.is_empty());
    }

    #[test]
    fn command_preserves_spaces_unicode_quotes_and_trailing_slashes() {
        let key = Uuid::nil();
        assert_eq!(
            relaunch_command("C:\\日本語 App\\client.exe", key),
            format!("\"C:\\日本語 App\\client.exe\" --launch-app {key}")
        );
        assert_eq!(quote_argument("a\"b\\"), "\"a\\\"b\\\\\"");
    }

    #[test]
    fn silent_launch_attaches_existing_window_or_sends_launch_and_completes() {
        let mut tracker = SilentLaunchTracker::default();
        let k1 = Uuid::new_v4();
        let k2 = Uuid::new_v4();
        assert!(tracker.start(SilentLaunch::new(k1, 1, "10.144.144.2:47800", "Studio Mac", "com.adobe.Photoshop", "Photoshop", 1000)));
        // Duplicate trigger coalesces.
        assert!(!tracker.start(SilentLaunch::new(k1, 1, "10.144.144.2:47800", "Studio Mac", "com.adobe.Photoshop", "Photoshop", 1100)));
        assert!(tracker.start(SilentLaunch::new(k2, 1, "10.144.144.2:47800", "Studio Mac", "com.apple.Notes", "Notes", 1000)));
        assert!(tracker.has_pending());

        let actions = tracker.on_connected(1, &[(42, Some("com.adobe.Photoshop"))]);
        assert_eq!(
            actions,
            vec![
                SilentLaunchAction::AttachExistingWindow { server_id: 1, window_id: 42 },
                SilentLaunchAction::SendLaunch { server_id: 1, bundle_id: "com.apple.Notes".into() },
            ]
        );
        // Repeated on_connected does not duplicate LaunchApp.
        assert!(tracker.on_connected(1, &[(42, Some("com.adobe.Photoshop"))]).is_empty());

        let done1 = tracker.on_window_opened(1, Some("com.adobe.Photoshop"));
        assert_eq!(done1, vec![SilentLaunchAction::Complete { key: k1 }]);
        assert!(tracker.has_pending());

        let done2 = tracker.on_window_opened(1, Some("com.apple.Notes"));
        assert_eq!(done2, vec![SilentLaunchAction::Complete { key: k2 }]);
        assert!(!tracker.has_pending());
    }

    #[test]
    fn silent_launch_handles_connection_failure_launch_error_and_timeout() {
        let mut tracker = SilentLaunchTracker::default();
        let k_conn = Uuid::new_v4();
        let k_err = Uuid::new_v4();
        let k_timeout = Uuid::new_v4();
        tracker.start(SilentLaunch::new(k_conn, 1, "h1:47800", "Mac1", "app.a", "App A", 0));
        tracker.start(SilentLaunch::new(k_err, 2, "h2:47800", "PC2", "win.b.12345678", "App B", 0));
        tracker.start(SilentLaunch::new(k_timeout, 3, "h3:47800", "PC3", "win.c.12345678", "App C", 5_000));

        let conn_fail = tracker.on_connection_failed(1, "unreachable");
        assert_eq!(
            conn_fail,
            vec![SilentLaunchAction::Fail {
                key: k_conn,
                app_name: "App A".into(),
                server_name: "Mac1".into(),
                failure: SilentLaunchFailure::ConnectionFailed("unreachable".into()),
            }]
        );

        let _ = tracker.on_connected(2, &[]);
        let launch_fail = tracker.on_launch_error(2, "App is not enabled for sharing");
        assert_eq!(
            launch_fail,
            vec![SilentLaunchAction::Fail {
                key: k_err,
                app_name: "App B".into(),
                server_name: "PC2".into(),
                failure: SilentLaunchFailure::LaunchFailed("App is not enabled for sharing".into()),
            }]
        );

        assert!(tracker.poll_timeouts(19_999).is_empty());
        let timed_out = tracker.poll_timeouts(20_000);
        assert_eq!(
            timed_out,
            vec![SilentLaunchAction::Fail {
                key: k_timeout,
                app_name: "App C".into(),
                server_name: "PC3".into(),
                failure: SilentLaunchFailure::TimedOut,
            }]
        );
        assert!(!tracker.has_pending());
    }
}
