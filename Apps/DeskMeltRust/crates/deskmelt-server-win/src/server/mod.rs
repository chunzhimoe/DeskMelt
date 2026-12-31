//! The server: state shared by all connections, the listener and one session per client.

mod audio;
mod auto_open;
mod control_target;
mod gamepad;
mod input;
mod listener;
mod outbox;
mod session;
mod stream;
mod transfer;
#[cfg(test)]
mod codec_fixture;

use std::collections::{HashMap, HashSet};
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use dm_core::device_identity::DeviceIdentity;
use dm_core::device_permissions::{DeviceAction, DevicePermissions, TrustedDeviceRecord, TrustedDeviceStore};
use dm_protocol::ControlMessage;

use uuid::Uuid;

pub use listener::listen;
use outbox::Outbox;

use crate::config::{self, InstanceArguments, Settings};
use crate::win::catalog::Registry;
use crate::win::{credential, network_auth};

/// The version, the running executable's size and modification time, and the start time, so that a client can tell
/// a stale deployment from a current one. Everything but the version is left out when it cannot be read.
fn running_build() -> dm_protocol::ServerBuild {
    let seconds = |time: std::time::SystemTime| time.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_secs_f64());
    let metadata = std::env::current_exe().ok().and_then(|path| std::fs::metadata(path).ok());
    dm_protocol::ServerBuild {
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        executable_size: metadata.as_ref().map(|m| m.len()),
        executable_modified_at: metadata.and_then(|m| m.modified().ok()).and_then(seconds),
        started_at: seconds(std::time::SystemTime::now()),
    }
}

pub struct Server {
    pub encoding_capabilities: crate::encoding::Capabilities,
    pub arguments: InstanceArguments,
    pub settings_path: PathBuf,
    pub settings: RwLock<Settings>,
    pub pairing_code: RwLock<String>,
    /// The six digits on show while the "Pair with Code" window is open (G-94).
    pub one_time_code: crate::one_time_code::OneTimeCodeSlot,
    /// New for every run, so that clients do not reopen window IDs of an earlier one.
    pub instance_id: Uuid,
    /// Which build runs here and since when; told to clients in `helloAck`.
    pub build: dm_protocol::ServerBuild,
    pub computer_name: String,
    /// The bound port remains unchanged when a new port is saved for the next run.
    listening_port: u16,
    /// Optional explicit IP address the listener bound to (unchanged until restart).
    listening_bind: Option<IpAddr>,
    /// Persistent Ed25519 identity of this server instance (seed stored in Windows Credential Manager).
    pub device_identity: DeviceIdentity,
    /// Path to `trusted_devices.json` beside `settings.json`.
    pub trusted_devices_path: PathBuf,
    /// Paired/revoked client devices and their per-device RBAC permissions.
    pub trusted_devices: RwLock<TrustedDeviceStore>,
    pub authorizer: network_auth::NetworkAuthorizer,
    pub registry: Mutex<Registry>,
    /// The latest operation of any client on each app, for opening the windows an operation brought up (W-126).
    pub operations: Arc<auto_open::OperationLedger>,
    /// What the clients show and work on, for one that works this PC without a picture (G-118).
    pub controls: control_target::Controls,
    clients: AtomicUsize,
    /// Only connections past authentication; TCP availability probes must not create power demand.
    authenticated_clients: AtomicUsize,
    /// Connections past hello: listener_id -> (optional cryptographic peer device_id, Outbox).
    listeners: Mutex<HashMap<u64, (Option<String>, Outbox)>>,
    next_listener: AtomicU64,
    /// The listeners whose clients asked for notifications (protocol 18).
    notification_listeners: Mutex<HashSet<u64>>,
    /// Why the port could not be listened on (taken by another program); the server then stays in the tray and says so.
    listen_error: Mutex<Option<String>>,
}

impl Server {
    pub fn new(arguments: InstanceArguments, settings_path: PathBuf, settings: Settings, encoding_capabilities: crate::encoding::Capabilities) -> Self {
        let pairing_code = credential::pairing_code(arguments.folder_name());
        let device_identity = credential::device_identity(arguments.folder_name());
        let trusted_devices_path = config::trusted_devices_path(&settings_path);
        let trusted_devices = TrustedDeviceStore::load(&trusted_devices_path);
        let listening_port = arguments.port.unwrap_or_else(|| settings.effective_port());
        let listening_bind = arguments.bind.or_else(|| settings.parsed_bind_address().ok().flatten());
        Self {
            encoding_capabilities,
            arguments,
            settings_path,
            settings: RwLock::new(settings),
            pairing_code: RwLock::new(pairing_code),
            one_time_code: Default::default(),
            instance_id: Uuid::new_v4(),
            build: running_build(),
            computer_name: std::env::var("COMPUTERNAME").unwrap_or_else(|_| "Windows PC".into()),
            listening_port,
            listening_bind,
            device_identity,
            trusted_devices_path,
            trusted_devices: RwLock::new(trusted_devices),
            authorizer: network_auth::NetworkAuthorizer::default(),
            registry: Mutex::new(Registry::default()),
            operations: Arc::default(),
            controls: Default::default(),
            clients: AtomicUsize::new(0),
            authenticated_clients: AtomicUsize::new(0),
            listeners: Mutex::new(HashMap::new()),
            next_listener: AtomicU64::new(0),
            notification_listeners: Mutex::new(HashSet::new()),
            listen_error: Mutex::new(None),
        }
    }

    pub fn port(&self) -> u16 {
        self.listening_port
    }

    pub fn bind_address(&self) -> Option<IpAddr> {
        self.listening_bind
    }

    pub fn set_listen_error(&self, reason: String) {
        *self.listen_error.lock().unwrap() = Some(reason);
    }

    /// Why the server is not listening, or `None` while it is.
    pub fn listen_error(&self) -> Option<String> {
        self.listen_error.lock().unwrap().clone()
    }

    pub fn name(&self) -> String {
        self.settings.read().unwrap().display_name(&self.computer_name)
    }

    pub fn client_count(&self) -> usize {
        self.clients.load(Ordering::Relaxed)
    }

    /// A lock-free power-demand snapshot, distinct from the tray's raw TCP connection count.
    pub fn has_authenticated_clients(&self) -> bool {
        self.authenticated_clients.load(Ordering::Acquire) != 0
    }

    /// Persist before publishing, just as the settings form does. No native calls run under the settings lock.
    pub fn set_keeps_screen_unlocked(&self, value: bool) -> std::io::Result<()> {
        let mut settings = self.settings.write().unwrap();
        let mut updated = settings.clone();
        updated.keeps_screen_unlocked = value;
        crate::settings_form::save_settings(&mut settings, updated, &self.settings_path)
    }

    /// Marks the first-run setup guide completed (persisted to `settings.json`).
    pub fn set_has_completed_setup(&self, value: bool) -> std::io::Result<()> {
        let mut settings = self.settings.write().unwrap();
        let mut updated = settings.clone();
        updated.has_completed_setup = value;
        crate::settings_form::save_settings(&mut settings, updated, &self.settings_path)
    }

    fn add_listener(&self, device_id: Option<String>, outbox: Outbox) -> u64 {
        let id = self.next_listener.fetch_add(1, Ordering::Relaxed);
        let mut listeners = self.listeners.lock().unwrap();
        listeners.insert(id, (device_id, outbox));
        self.authenticated_clients.store(listeners.len(), Ordering::Release);
        id
    }

    fn remove_listener(&self, id: u64) {
        {
            let mut listeners = self.listeners.lock().unwrap();
            listeners.remove(&id);
            self.authenticated_clients.store(listeners.len(), Ordering::Release);
        }
        self.notification_listeners.lock().unwrap().remove(&id);
    }

    /// Resolves effective RBAC permissions for a session. Returns `None` if a cryptographic device has been revoked
    /// or removed from the trusted registry.
    pub fn permissions_for(&self, device_id: Option<&str>) -> Option<DevicePermissions> {
        let Some(device_id) = device_id else {
            return Some(DevicePermissions::full_access());
        };
        let store = self.trusted_devices.read().unwrap();
        let record = store.get(device_id)?;
        (!record.revoked).then(|| record.permissions.clone())
    }

    /// Registers a newly paired device (or updates `last_seen` if already trusted) and persists `trusted_devices.json`.
    pub fn record_trusted_device(&self, device_id: &str, public_key_hex: &str, device_name: &str) {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let mut store = self.trusted_devices.write().unwrap();
        if store.is_trusted(device_id) {
            store.touch_last_seen(device_id, now, Some(device_name));
        } else {
            store.trust_device(
                device_id.to_string(),
                public_key_hex.to_string(),
                device_name.to_string(),
                now,
                DevicePermissions::full_access(),
            );
        }
        if let Err(error) = store.save(&self.trusted_devices_path) {
            crate::log!("cannot save trusted devices: {error}");
        }
    }

    /// Updates per-device RBAC permissions and persists `trusted_devices.json`.
    pub fn update_device_permissions(&self, device_id: &str, permissions: DevicePermissions) -> bool {
        let mut store = self.trusted_devices.write().unwrap();
        if !store.update_permissions(device_id, permissions) {
            return false;
        }
        if let Err(error) = store.save(&self.trusted_devices_path) {
            crate::log!("cannot save trusted devices: {error}");
        }
        true
    }

    /// Revokes `device_id`, persists the registry, AND immediately closes all active sessions for that device.
    pub fn revoke_device(&self, device_id: &str) -> bool {
        let changed = {
            let mut store = self.trusted_devices.write().unwrap();
            let changed = store.revoke(device_id);
            if changed
                && let Err(error) = store.save(&self.trusted_devices_path)
            {
                crate::log!("cannot save trusted devices: {error}");
            }
            changed
        };
        if changed {
            self.disconnect_device(device_id);
        }
        changed
    }

    /// Permanently deletes `device_id`, persists the registry, AND immediately closes all active sessions for it.
    pub fn remove_device(&self, device_id: &str) -> bool {
        let changed = {
            let mut store = self.trusted_devices.write().unwrap();
            let changed = store.remove(device_id);
            if changed
                && let Err(error) = store.save(&self.trusted_devices_path)
            {
                crate::log!("cannot save trusted devices: {error}");
            }
            changed
        };
        if changed {
            self.disconnect_device(device_id);
        }
        changed
    }

    /// Snapshot of all registered devices for the Settings UI.
    pub fn trusted_device_list(&self) -> Vec<TrustedDeviceRecord> {
        self.trusted_devices.read().unwrap().devices().to_vec()
    }

    /// Immediately closes every active authenticated session belonging to `device_id`.
    pub fn disconnect_device(&self, device_id: &str) {
        let to_close: Vec<Outbox> = self
            .listeners
            .lock()
            .unwrap()
            .values()
            .filter(|(peer_id, _)| peer_id.as_deref().is_some_and(|id| id.eq_ignore_ascii_case(device_id)))
            .map(|(_, outbox)| outbox.clone())
            .collect();
        for outbox in to_close {
            outbox.close();
        }
    }

    /// The client of `listener` asked for notifications, or no longer wants them.
    fn set_notifications(&self, listener: u64, is_enabled: bool) {
        let mut wanting = self.notification_listeners.lock().unwrap();
        if is_enabled {
            wanting.insert(listener);
        } else {
            wanting.remove(&listener);
        }
    }

    /// Whether the setting is on and some client asked for notifications.
    pub fn wants_notifications(&self) -> bool {
        self.settings.read().unwrap().forwards_notifications && !self.notification_listeners.lock().unwrap().is_empty()
    }

    /// Sends a message to the connections that asked for notifications.
    pub fn broadcast_notification(&self, message: ControlMessage) {
        if !self.settings.read().unwrap().forwards_notifications {
            return;
        }
        let wanting = self.notification_listeners.lock().unwrap();
        for (id, (peer_id, outbox)) in self.listeners.lock().unwrap().iter() {
            if wanting.contains(id)
                && self.permissions_for(peer_id.as_deref()).is_some_and(|p| p.permits_action(DeviceAction::View))
            {
                outbox.send(message.clone());
            }
        }
    }

    pub fn has_listeners(&self) -> bool {
        !self.listeners.lock().unwrap().is_empty()
    }

    /// Sends a message to every connection past hello, enforcing Clipboard RBAC for clipboard broadcasts.
    pub fn broadcast(&self, message: ControlMessage) {
        let is_clipboard = matches!(&message, ControlMessage::Clipboard { .. });
        for (peer_id, outbox) in self.listeners.lock().unwrap().values() {
            if is_clipboard
                && !self.permissions_for(peer_id.as_deref()).is_some_and(|p| p.permits_action(DeviceAction::Clipboard))
            {
                continue;
            }
            outbox.send(message.clone());
        }
    }

    pub fn regenerate_pairing_code(&self) -> windows::core::Result<()> {
        let code = dm_core::pairing::generate();
        credential::write_pairing_code(self.arguments.folder_name(), &code)?;
        *self.pairing_code.write().unwrap() = code;
        // A six-digit code on show would hand out the old pairing code (G-94): its window closes.
        self.one_time_code.close();
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod integration_tests {
    use super::*;
    use dm_protocol::{ControlMessage, HEADER_SIZE, Hello, PROTOCOL_VERSION, WireMessage};
    use std::io::{Read, Write};
    use std::net::{Shutdown, TcpListener, TcpStream};
    use std::sync::Arc;
    use std::thread;
    use std::time::Duration;

    // Construct the server without Credential Manager or the user's settings file.
    pub(crate) fn test_server() -> Arc<Server> {
        let name = format!("test-{}", Uuid::new_v4());
        let settings_path = std::env::temp_dir().join(format!("deskmelt-test-{}", Uuid::new_v4()));
        let trusted_devices_path = config::trusted_devices_path(&settings_path);
        let mut settings = Settings::default();
        // Existing loopback unit tests speak plaintext directly; encrypted sessions & default-deny are covered in dedicated tests.
        settings.require_encryption = false;
        settings.app_sharing_policy.whitelist_only = false;
        Arc::new(Server {
            encoding_capabilities: crate::encoding::Capabilities {
                gpu_name: None,
                h264_encoder: None,
                hevc_encoder: None,
                h264_unavailable: None,
                hevc_unavailable: Some("not probed by this test".into()),
                needs_size_multiple_of_four: false,
            },
            arguments: InstanceArguments { instance: Some(name), port: Some(0), bind: None, suppress_welcome: true },
            settings_path,
            settings: RwLock::new(settings),
            pairing_code: RwLock::new("ABCDEFGH".into()),
            one_time_code: Default::default(),
            instance_id: Uuid::new_v4(),
            build: running_build(),
            computer_name: "Test".into(),
            listening_port: 0,
            listening_bind: None,
            device_identity: DeviceIdentity::from_seed([0x55u8; 32]),
            trusted_devices_path,
            trusted_devices: RwLock::new(TrustedDeviceStore::default()),
            authorizer: network_auth::NetworkAuthorizer::default(),
            registry: Mutex::new(Registry::default()),
            operations: Arc::default(),
            controls: Default::default(),
            clients: AtomicUsize::new(0),
            authenticated_clients: AtomicUsize::new(0),
            listeners: Mutex::new(HashMap::new()),
            next_listener: AtomicU64::new(0),
            notification_listeners: Mutex::new(HashSet::new()),
            listen_error: Mutex::new(None),
        })
    }

    fn receive(stream: &mut TcpStream) -> WireMessage {
        let mut header = [0; HEADER_SIZE];
        stream.read_exact(&mut header).unwrap();
        let (kind, length) = dm_protocol::parse_header(&header).unwrap();
        let mut payload = vec![0; length];
        stream.read_exact(&mut payload).unwrap();
        dm_protocol::decode(kind, &payload).unwrap()
    }

    #[test]
    fn loopback_session_authenticates_and_answers_ping() {
        let server = test_server();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let running = server.clone();
        let worker = thread::spawn(move || {
            let (stream, peer) = listener.accept().unwrap();
            session::run(running, stream, peer);
        });
        let mut client = TcpStream::connect(address).unwrap();
        assert!(!server.has_authenticated_clients(), "a TCP connection is not a power lease");
        client.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let hello = Hello {
            protocol_version: PROTOCOL_VERSION,
            app_version: "test".into(),
            device_name: "test".into(),
            pairing_code: "ABCDEFGH".into(),
            keyboard_type: None,
            right_command_is_windows_key: None,
            accepts_video_canvas: None,
            max_video_width: None,
            max_video_height: None,
            draws_remote_pointer: None,
        };
        client
            .write_all(&dm_protocol::encode(&WireMessage::Control(ControlMessage::Hello { value: hello })).unwrap())
            .unwrap();
        assert!(matches!(receive(&mut client), WireMessage::Control(ControlMessage::HelloAck { .. })));
        assert!(server.has_authenticated_clients());
        client
            .write_all(&dm_protocol::encode(&WireMessage::Control(ControlMessage::Ping { client_time: 42 })).unwrap())
            .unwrap();
        // Session-state messages may arrive before the pong.
        loop {
            if matches!(receive(&mut client), WireMessage::Control(ControlMessage::Pong { client_time: 42, .. })) {
                break;
            }
        }
        client.shutdown(Shutdown::Both).unwrap();
        worker.join().unwrap();
        assert_eq!(server.client_count(), 0);
        assert!(!server.has_authenticated_clients());
    }

    fn send(stream: &mut TcpStream, message: ControlMessage) {
        stream.write_all(&dm_protocol::encode(&WireMessage::Control(message)).unwrap()).unwrap();
    }

    fn next_target(stream: &mut TcpStream) -> Option<dm_protocol::WindowInfo> {
        loop {
            if let WireMessage::Control(ControlMessage::ControlTarget { window }) = receive(stream) {
                return window;
            }
        }
    }

    /// G-118: a client without a picture is told what another client shows, at once and with every change, and a client
    /// that does not know the messages gets none of them.
    #[test]
    fn controls_only_client_follows_what_another_shows() {
        let server = test_server();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let running = server.clone();
        let sessions = thread::spawn(move || {
            let sessions: Vec<_> = (0..2)
                .map(|_| {
                    let ((stream, peer), server) = (listener.accept().unwrap(), running.clone());
                    thread::spawn(move || session::run(server, stream, peer))
                })
                .collect();
            sessions.into_iter().for_each(|session| session.join().unwrap());
        });
        let connect = |draws_remote_pointer| {
            let mut client = TcpStream::connect(address).unwrap();
            client.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
            let hello = Hello {
                protocol_version: PROTOCOL_VERSION,
                app_version: "test".into(),
                device_name: "test".into(),
                pairing_code: "ABCDEFGH".into(),
                keyboard_type: None,
                right_command_is_windows_key: None,
                accepts_video_canvas: None,
                max_video_width: None,
                max_video_height: None,
                draws_remote_pointer,
            };
            send(&mut client, ControlMessage::Hello { value: hello });
            match receive(&mut client) {
                WireMessage::Control(ControlMessage::HelloAck { value }) => assert_eq!(value.supports_controls_only, Some(true)),
                other => panic!("unexpected answer {other:?}"),
            }
            client
        };
        let (mut older, mut controller) = (connect(None), connect(Some(true)));
        send(&mut controller, ControlMessage::SetControlsOnly { is_enabled: true });
        assert!(next_target(&mut controller).is_none());
        // Another client shows the main display (its ID is fixed), then goes away.
        let display = server.registry.lock().unwrap().info(u32::MAX);
        if display.is_some() {
            server.controls.change(|rule| rule.choose(999, 1, u32::MAX, true));
            assert_eq!(next_target(&mut controller).map(|window| window.window_id), Some(u32::MAX));
            server.controls.change(|rule| rule.end_session(999));
            assert!(next_target(&mut controller).is_none());
        } else {
            eprintln!("no display here: only the first message was checked");
        }
        send(&mut older, ControlMessage::Ping { client_time: 7 });
        loop {
            match receive(&mut older) {
                WireMessage::Control(ControlMessage::Pong { client_time: 7, .. }) => break,
                WireMessage::Control(ControlMessage::ControlTarget { .. } | ControlMessage::RemotePointer { .. }) => {
                    panic!("an older client would drop the connection at this message")
                }
                _ => {}
            }
        }
        for client in [older, controller] {
            client.shutdown(Shutdown::Both).unwrap();
        }
        sessions.join().unwrap();
    }

    /// One connection's answer to a hello with `code`: the pairing code in `helloAck`, or the refusal.
    fn answer_hello(server: &Arc<Server>, code: &str) -> std::result::Result<Option<String>, String> {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let running = server.clone();
        let worker = thread::spawn(move || {
            let (stream, peer) = listener.accept().unwrap();
            session::run(running, stream, peer);
        });
        let mut client = TcpStream::connect(address).unwrap();
        client.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let hello = Hello {
            protocol_version: PROTOCOL_VERSION,
            app_version: "test".into(),
            device_name: "phone".into(),
            pairing_code: code.into(),
            keyboard_type: None,
            right_command_is_windows_key: None,
            accepts_video_canvas: None,
            max_video_width: None,
            max_video_height: None,
            draws_remote_pointer: None,
        };
        client
            .write_all(&dm_protocol::encode(&WireMessage::Control(ControlMessage::Hello { value: hello })).unwrap())
            .unwrap();
        let answer = match receive(&mut client) {
            WireMessage::Control(ControlMessage::HelloAck { value }) => Ok(value.pairing_code),
            WireMessage::Control(ControlMessage::Error { message }) => Err(message),
            other => panic!("unexpected answer {other:?}"),
        };
        client.shutdown(Shutdown::Both).unwrap();
        worker.join().unwrap();
        answer
    }

    /// G-94: the six digits "Pair with Code" shows let a client in once, and its `helloAck` carries the pairing code.
    #[test]
    fn six_digit_code_passes_once_and_hands_out_the_pairing_code() {
        use crate::localization::text;
        use dm_core::one_time_pairing_code::OneTimePairingCode;
        let server = test_server();
        assert_eq!(answer_hello(&server, "123456"), Err(text("error.one_time_code_not_shown", &[])));
        server.one_time_code.open_with(OneTimePairingCode::with_code("123456".into(), server.one_time_code.now()));
        assert_eq!(answer_hello(&server, "000000"), Err(text("error.one_time_code_wrong", &[])));
        assert_eq!(answer_hello(&server, "123 456"), Ok(Some("ABCDEFGH".into())));
        assert_eq!(server.one_time_code.current().unwrap().paired_device.as_deref(), Some("phone"));
        assert_eq!(answer_hello(&server, "123456"), Err(text("error.one_time_code_not_shown", &[])), "a code passes once");
        assert_eq!(answer_hello(&server, "ABCDEFGH"), Ok(None), "the pairing code is not sent back");
        server.one_time_code.open_with(OneTimePairingCode::with_code("111111".into(), server.one_time_code.now()));
        for wrong in ["000001", "000002", "000003", "000004"] {
            assert_eq!(answer_hello(&server, wrong), Err(text("error.one_time_code_wrong", &[])));
        }
        assert_eq!(answer_hello(&server, "000005"), Err(text("error.one_time_code_locked", &[])));
        assert_eq!(answer_hello(&server, "111111"), Err(text("error.one_time_code_locked", &[])));
    }

    #[test]
    fn power_demand_tracks_all_authenticated_listeners_without_counting_raw_tcp_clients() {
        let server = test_server();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let _client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (stream, _) = listener.accept().unwrap();
        server.clients.store(1, Ordering::Relaxed);
        assert!(!server.has_authenticated_clients());
        let outbox = Outbox::plain(stream);
        let first = server.add_listener(None, outbox.clone());
        let second = server.add_listener(None, outbox);
        assert!(server.has_authenticated_clients());
        server.remove_listener(first);
        assert!(server.has_authenticated_clients(), "one authenticated listener remains");
        server.remove_listener(first);
        assert!(server.has_authenticated_clients(), "duplicate cleanup cannot decrement the other listener");
        server.remove_listener(second);
        assert!(!server.has_authenticated_clients());
        assert_eq!(server.client_count(), 1, "the preexisting raw TCP metric is independent");
    }

    #[test]
    fn keep_unlocked_setter_persists_and_rolls_back_when_saving_fails() {
        let server = test_server();
        server.set_keeps_screen_unlocked(true).unwrap();
        assert!(server.settings.read().unwrap().keeps_screen_unlocked);
        assert!(Settings::load_or_create(&server.settings_path).unwrap().keeps_screen_unlocked);
        std::fs::remove_file(&server.settings_path).unwrap();
        // A directory cannot be replaced by the settings JSON; keep the current running value on this failure.
        std::fs::create_dir(&server.settings_path).unwrap();
        assert!(server.set_keeps_screen_unlocked(false).is_err());
        assert!(server.settings.read().unwrap().keeps_screen_unlocked);
        std::fs::remove_dir(&server.settings_path).unwrap();
        std::fs::remove_file(server.settings_path.with_extension("json.tmp")).unwrap();
    }
}
