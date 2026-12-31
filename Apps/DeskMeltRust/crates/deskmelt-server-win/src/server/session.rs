//! One client connection (`ClientSession` on the Mac). A reader thread decodes frames and answers what is quick
//! (hello, ping); listing windows and thumbnails go to a worker thread with its own Direct3D device, so that they never
//! hold up the pings the client measures its clock with.
//!
//! Messages for features this server does not have are answered with "nothing" as `docs/windows-wise-token.md` §5.7
//! lists; unknown messages are logged and skipped rather than closing the connection.

use crate::localization::text;
use std::io::{self, Read};
use std::net::{SocketAddr, TcpStream};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Sender};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use dm_core::app_sharing_policy::is_valid_app_identifier;
use dm_core::device_permissions::{DeviceAction, DevicePermissions};
use dm_core::elevated_control::{Consent, HelperPresence};
use dm_core::gamepad;
use dm_core::secure_channel::{EncryptedReader, MAGIC, SecureChannelError, TransportReader, server_handshake};
use dm_protocol::{
    AudioMode, ControlMessage, FilePurpose, FrameError, HEADER_SIZE, Hello, HelloAck, PROTOCOL_VERSION,
    RemoteSessionState, ServerPlatform, StreamActivity, WindowInfo, WireMessage,
};
use socket2::{SockRef, TcpKeepalive};
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};

use super::Server;
use super::audio::AudioPipeline;
use super::auto_open::{self, Recorder, Watcher};
use super::control_target::Participant;
use super::gamepad::Gamepad;
use super::input::{ElevatedSwitch, Injector, event_position};
use super::outbox::Outbox;
use super::stream::{self, Context, StreamTable};
use super::transfer::{Drops, Offers, Transfers};
use crate::log;
use crate::win::apps::{self, App};
use crate::win::catalog::Source;
use crate::win::thumbnail::Thumbnailer;
use crate::win::{clock, notifications, session_state, vigem, window};

/// Work for the worker thread.
enum Request {
    ListWindows { permissions: DevicePermissions, peer_device_id: Option<String> },
    Thumbnail { window_id: u32, max_pixel_size: u32, permissions: DevicePermissions, peer_device_id: Option<String> },
    CloseWindow { window_id: u32, permissions: DevicePermissions, peer_device_id: Option<String> },
    ListApps { permissions: DevicePermissions, peer_device_id: Option<String> },
    LaunchApp { bundle_id: String, permissions: DevicePermissions, peer_device_id: Option<String> },
    QuitApp { bundle_id: String, permissions: DevicePermissions, peer_device_id: Option<String> },
    AppIcon { bundle_id: String, permissions: DevicePermissions, peer_device_id: Option<String> },
    OpenNotification { id: u32, app_id: Option<String> },
}

/// Cryptographic identity established by `EAPP\x01` handshake (`None` only for allowed legacy plaintext sessions).
#[derive(Clone, Debug)]
struct PeerIdentity {
    device_id: String,
    public_key_hex: String,
}

pub fn run(server: Arc<Server>, stream: TcpStream, peer: SocketAddr) {
    server.clients.fetch_add(1, Ordering::Relaxed);
    log!("{peer} connected");
    let result = serve(&server, stream, peer);
    server.clients.fetch_sub(1, Ordering::Relaxed);
    match result {
        Ok(()) => log!("{peer} disconnected"),
        Err(error) => log!("{peer} disconnected: {error}"),
    }
}

fn serve(server: &Arc<Server>, stream: TcpStream, peer: SocketAddr) -> io::Result<()> {
    stream.set_nodelay(true)?;
    // Every value is given, the same as the Mac's (P-tcp-keepalive): without an interval socket2 passes 0 ms to Windows, and a
    // client that only stopped reading for 10 s was cut off as if it had gone (W-109).
    use dm_core::tcp_keepalive::{IDLE, INTERVAL, PROBES};
    let keepalive = TcpKeepalive::new().with_time(IDLE).with_interval(INTERVAL).with_retries(PROBES);
    let _ = SockRef::from(&stream).set_tcp_keepalive(&keepalive);
    let mut reader = stream.try_clone()?;
    // A client that left without a FIN would keep its session and its windows' capture: nothing read for this long ends the
    // connection (G-81, P-server-silence). Clients ping every second.
    reader.set_read_timeout(Some(dm_core::server_silence::SILENCE_LIMIT))?;
    // A client that stops reading fills the socket's buffers and a write would wait for ever, holding the send lock and,
    // through a pong, the reader thread too: a write stuck this long fails, and `Outbox` then closes the connection.
    stream.set_write_timeout(Some(dm_core::server_silence::SILENCE_LIMIT))?;

    // Auto-detect `EAPP\x01` encrypted preamble vs legacy plaintext 5-byte frame header.
    let mut initial_5 = [0u8; HEADER_SIZE];
    match reader.read_exact(&mut initial_5) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
        Err(error) => return Err(error),
    }

    let (mut transport_reader, sender, peer_identity, mut pending_header) = if initial_5 == MAGIC {
        let mut handshake_stream = stream.try_clone()?;
        let outcome = match server_handshake(&mut handshake_stream, &server.device_identity, Some(initial_5)) {
            Ok(outcome) => outcome,
            Err(error) => {
                log!("{peer}: secure handshake failed: {error}");
                let _ = stream.shutdown(std::net::Shutdown::Both);
                return Ok(());
            }
        };
        log!("{peer}: encrypted session verified (device {}, fingerprint {})", outcome.peer_device_id, outcome.peer_fingerprint);
        let peer_id = PeerIdentity {
            device_id: outcome.peer_device_id,
            public_key_hex: outcome.peer_public_key_hex,
        };
        let enc_reader = TransportReader::Encrypted(EncryptedReader::new(reader, outcome.recv_key));
        let outbox = Outbox::encrypted(stream, outcome.send_key);
        (enc_reader, outbox, Some(peer_id), None)
    } else {
        let settings = server.settings.read().unwrap().clone();
        let plaintext_allowed = !settings.require_encryption
            || (settings.allow_legacy_plaintext_on_tailscale && dm_core::address::is_allowed(peer.ip()));
        if !plaintext_allowed {
            log!("{peer}: refused plaintext connection (require_encryption=true)");
            let _ = stream.shutdown(std::net::Shutdown::Both);
            return Ok(());
        }
        (TransportReader::Plain(reader), Outbox::plain(stream), None, Some(initial_5))
    };

    let _runtime = crate::win::runtime::Mta::new().map_err(|error| io::Error::other(error.to_string()))?;
    let requests = start_worker(server.clone(), sender.clone());
    let mut streams = Streams {
        table: Arc::new(StreamTable::default()),
        watching: Arc::new(std::sync::atomic::AtomicBool::new(true)),
        injector: None,
        audio: None,
        transfers: None,
        gamepad: None,
        listener: None,
        auto_open: None,
        controls: None,
        accepts_video_canvas: false,
        max_video_size: None,
        consent: Arc::default(),
    };
    let result = receive(
        server,
        &mut transport_reader,
        &mut pending_header,
        &sender,
        &requests,
        &mut streams,
        peer,
        peer_identity.as_ref(),
    );
    // Do not wait for an encoder callback blocked in a socket write while stopping its worker.
    let _ = transport_reader.get_ref().shutdown(std::net::Shutdown::Both);
    streams.watching.store(false, Ordering::Relaxed);
    // Lets go of what the client's pad held and unplugs it.
    streams.gamepad = None;
    streams.auto_open = None;
    streams.controls = None;
    if let Some(listener) = streams.listener {
        server.remove_listener(listener);
    }
    for stream in streams.table.take_all() {
        stream.stop();
    }
    result
}

struct Streams {
    table: Arc<StreamTable>,
    /// Cleared when the connection ends, which stops the session state thread.
    watching: Arc<std::sync::atomic::AtomicBool>,
    /// Made at hello, with the server's ⌘ mapping; dropping it releases what is held.
    injector: Option<Injector>,
    audio: Option<AudioPipeline>,
    /// File transfers, started at hello.
    transfers: Option<Transfers>,
    /// The client's game controller as a virtual pad, when hello found the driver (`virtualGamepad`).
    gamepad: Option<Gamepad>,
    /// This connection in the server's list for the clipboard.
    listener: Option<u64>,
    /// Opens the windows the client's operations bring up (W-126), from hello on.
    auto_open: Option<Watcher>,
    /// This connection's part in "Controls Only" (G-118), from hello on.
    controls: Option<Participant>,
    /// The client draws a video larger than its window (`Hello.acceptsVideoCanvas`).
    accepts_video_canvas: bool,
    /// The largest picture the client's decoder takes (`Hello.maxVideoWidth` / `maxVideoHeight`, G-59); every stream's
    /// video is fitted into it.
    max_video_size: Option<dm_core::video_limit::VideoSizeLimit>,
    /// To control administrator windows and User Account Control prompts (W-136).
    consent: Arc<Consent>,
}

fn receive(
    server: &Arc<Server>,
    reader: &mut TransportReader<TcpStream>,
    pending_header: &mut Option<[u8; HEADER_SIZE]>,
    sender: &Outbox,
    requests: &Sender<Request>,
    streams: &mut Streams,
    peer: SocketAddr,
    peer_identity: Option<&PeerIdentity>,
) -> io::Result<()> {
    let mut is_authenticated = false;
    let mut last_stream_generation = streams.table.generation();
    let mut last_message = Instant::now();
    loop {
        let message = match read_message(reader, pending_header) {
            Ok(message) => message,
            Err(ReadError::Io(error)) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
            Err(ReadError::Io(error)) if matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {
                // The read timeout and a failed TCP keep-alive give the same error: say how long it really was (W-109).
                let silent = last_message.elapsed().as_secs_f64();
                if last_message.elapsed() + Duration::from_secs(1) >= dm_core::server_silence::SILENCE_LIMIT {
                    log!("{peer}: closed: nothing came from the client for {silent:.1} s");
                } else {
                    log!("{peer}: closed: the connection timed out {silent:.1} s after the last message: {error}");
                }
                return Ok(());
            }
            Err(ReadError::Io(error)) => return Err(error),
            Err(ReadError::Crypto(error)) => {
                log!("{peer}: closed on encrypted transport error: {error}");
                return Err(io::Error::new(io::ErrorKind::InvalidData, error.to_string()));
            }
            Err(ReadError::Frame(FrameError::Json(error))) => {
                // A control message this server cannot read closes the connection, as on the Mac (`MessageConnection`):
                // a new message needs a protocol version of its own, and peers of another version are refused at the
                // hello (G-75 L5; CLAUDE.md "Protocol").
                log!("{peer}: closed on a control message it cannot read: {error}");
                return Err(io::Error::new(io::ErrorKind::InvalidData, error.to_string()));
            }
            Err(ReadError::Frame(error)) => return Err(io::Error::new(io::ErrorKind::InvalidData, error.to_string())),
        };
        last_message = Instant::now();
        let peer_device_id = peer_identity.map(|id| id.device_id.as_str());
        if is_authenticated {
            let Some(permissions) = server.permissions_for(peer_device_id) else {
                log!("{peer}: device revoked during active session; closing");
                reject(sender, &text("error.device_revoked", &[]));
                return Ok(());
            };
            if let WireMessage::File(packet) = message {
                if permissions.permits_action(DeviceAction::FileTransfer)
                    && let Some(transfers) = streams.transfers.as_ref()
                {
                    transfers.receive(packet);
                }
                continue;
            }
            if let WireMessage::Gamepad(packet) = message {
                if permissions.permits_action(DeviceAction::Control)
                    && let Some(gamepad) = streams.gamepad.as_ref()
                {
                    match streams.table.with(packet.stream_id, |stream| stream.is_ended()) {
                        Some(false) => gamepad.packet(packet),
                        // A window that is gone holds nothing, also when no control message has cleared it away yet.
                        _ => gamepad.stream_closed(packet.stream_id),
                    }
                }
                continue;
            }
            let WireMessage::Control(message) = message else { continue };
            // Streams that ended on their own (the window closed) have told the client already.
            let ended = streams.table.take_ended();
            if !ended.is_empty()
                && let Some(injector) = &streams.injector
            {
                // The client's releases for a window that has gone (⌘ of ⌘W) are dropped below, for want of a stream: let go of
                // what this connection holds here, as for `CloseStream`.
                injector.release_all();
            }
            for stream in ended {
                if let Some(watcher) = &streams.auto_open
                    && stream.parent.is_none()
                {
                    watcher.forget_stream(stream.id);
                }
                if let Some(controls) = &streams.controls {
                    controls.end_stream(stream.id);
                }
                if let Some(injector) = &streams.injector {
                    injector.invalidate_elements(stream.id);
                }
                if let Some(gamepad) = &streams.gamepad {
                    gamepad.stream_closed(stream.id);
                }
                stream.stop();
            }
            if let ControlMessage::Clipboard { value } = message {
                let clipboard_enabled = server.settings.read().unwrap().clipboard_sharing_enabled;
                if clipboard_enabled && permissions.permits_action(DeviceAction::Clipboard) {
                    crate::win::clipboard::apply(value);
                }
            } else if let ControlMessage::SetNotificationForwarding { is_enabled } = &message {
                if let Some(listener) = streams.listener {
                    server.set_notifications(listener, *is_enabled && permissions.permits_action(DeviceAction::View));
                }
            } else if let ControlMessage::SetElevatedInput { is_enabled } = &message {
                if !permissions.permits_action(DeviceAction::Control) {
                    sender.send(ControlMessage::Error { message: text("error.permission_denied", &[]) });
                } else {
                    // Never on for a connection of this PC's own, which is not offered it (`watch_session_state`).
                    let is_enabled =
                        streams.injector.as_ref().is_some_and(|injector| injector.elevated_switch().give(*is_enabled));
                    log!(
                        "elevated: {peer}: control of administrator windows and prompts turned {} for this connection",
                        if is_enabled { "on" } else { "off" }
                    );
                }
            } else if let ControlMessage::SetControlsOnly { is_enabled } = &message {
                if *is_enabled && !permissions.permits_action(DeviceAction::Control) {
                    sender.send(ControlMessage::Error { message: text("error.permission_denied", &[]) });
                } else if let Some(controls) = &mut streams.controls {
                    controls.set_controls_only(*is_enabled);
                }
            } else if let ControlMessage::SetAudio { mode } = &message {
                if let Some(audio) = &streams.audio {
                    if *mode != AudioMode::Off && !permissions.permits_action(DeviceAction::Audio) {
                        audio.set_mode(AudioMode::Off);
                        sender.send(ControlMessage::Error { message: text("error.permission_denied", &[]) });
                    } else {
                        audio.set_mode(*mode);
                    }
                }
            } else if is_file_transfer_control(&message) {
                if permissions.permits_action(DeviceAction::FileTransfer) {
                    let _ = streams.transfers.as_ref().is_some_and(|transfers| transfers.handle(&message));
                } else {
                    sender.send(ControlMessage::Error { message: text("error.permission_denied", &[]) });
                }
            } else if !handle_stream_message(&message, server, sender, streams, &permissions, peer_device_id) {
                handle(message, sender, requests, &permissions, peer_device_id);
            }
            // viewedApps / entireMac follow the streams shown without inspecting windows on every FrameAck or input.
            // This runs after the message was handled, so a new stream's `StartCapture` comes before its sound is looked
            // for, as on the Mac (G-79: the sound's lookup there held up the picture of the window just opened).
            let stream_generation = streams.table.generation();
            if stream_generation != last_stream_generation {
                last_stream_generation = stream_generation;
                if let Some(audio) = &streams.audio {
                    audio.streams_changed();
                }
            }
            continue;
        }
        let WireMessage::Control(message) = message else { continue };
        let ControlMessage::Hello { value: hello } = message else {
            reject(sender, "hello expected");
            return Ok(());
        };
        match check_hello(server, &hello, peer, peer_identity) {
            Ok(is_short_code) => {
                is_authenticated = true;
                if let Some(id) = peer_identity {
                    server.record_trusted_device(&id.device_id, &id.public_key_hex, &hello.device_name);
                }
                let right_command_is_windows = hello.right_command_is_windows_key == Some(true);
                let command = server.settings.read().unwrap().command_key.mapping_for(right_command_is_windows);
                let session = auto_open::new_session();
                let recorder = Recorder { server: server.clone(), session };
                let injector = Injector::new(
                    command,
                    peer.to_string(),
                    sender.clone(),
                    Arc::downgrade(&streams.table),
                    recorder,
                    streams.consent.clone(),
                );
                streams.auto_open =
                    Some(Watcher::start(server.clone(), session, Arc::downgrade(&streams.table), sender.clone()));
                streams.controls = Some(Participant::start(
                    server.clone(),
                    session,
                    Arc::downgrade(&streams.table),
                    sender.clone(),
                    hello.draws_remote_pointer == Some(true),
                ));
                let elevated = injector.elevated_switch();
                let drops = Drops { streams: Arc::downgrade(&streams.table), dropper: injector.dropper() };
                streams.injector = Some(injector);
                streams.accepts_video_canvas = hello.accepts_video_canvas == Some(true);
                streams.max_video_size =
                    dm_core::video_limit::VideoSizeLimit::new(hello.max_video_width, hello.max_video_height);
                streams.audio = Some(AudioPipeline::new(sender.clone(), Arc::downgrade(&streams.table)));
                streams.transfers = Some(Transfers::start(server.clone(), sender.clone(), drops));
                let has_virtual_gamepad = vigem::is_available();
                streams.gamepad = if has_virtual_gamepad { Gamepad::start() } else { None };
                streams.listener = Some(server.add_listener(peer_identity.map(|id| id.device_id.clone()), sender.clone()));
                log!(
                    "{peer}: hello from {} ({}), ⌘ is {command:?} (client asked for the right ⌘ as Windows: {:?})",
                    hello.device_name,
                    hello.app_version,
                    hello.right_command_is_windows_key
                );
                sender.send(hello_ack(server, streams.gamepad.is_some(), is_short_code));
                if is_short_code {
                    log!("{peer}: {} paired with the six-digit code", hello.device_name);
                    server.one_time_code.finish(Some(&hello.device_name));
                }
                if let Some(cursor) = crate::win::cursor::current() {
                    sender.send(ControlMessage::Cursor { value: cursor });
                }
                let gamepad = streams.gamepad.as_ref().map(Gamepad::sender);
                watch_session_state(sender.clone(), streams.watching.clone(), gamepad, elevated, dm_core::address::is_own(peer.ip()));
            }
            Err(text) => {
                log!("{peer}: refused: {text}");
                reject(sender, &text);
                return Ok(());
            }
        }
    }
}

fn is_file_transfer_control(message: &ControlMessage) -> bool {
    matches!(
        message,
        ControlMessage::OfferFiles { .. }
            | ControlMessage::FileOfferAnswer { .. }
            | ControlMessage::FileAck { .. }
            | ControlMessage::FileTransferEnded { .. }
            | ControlMessage::CancelFileTransfer { .. }
    )
}

/// Messages about streams. Returns false for other messages.
fn handle_stream_message(
    message: &ControlMessage,
    server: &Arc<Server>,
    sender: &Outbox,
    streams: &mut Streams,
    permissions: &DevicePermissions,
    peer_device_id: Option<&str>,
) -> bool {
    let table = &streams.table;
    match message {
        ControlMessage::OpenStream { value } => {
            if !permissions.permits_action(DeviceAction::View) {
                sender.send(ControlMessage::Error { message: text("error.permission_denied", &[]) });
                return true;
            }
            let settings = server.settings.read().unwrap().clone();
            let selected = match settings
                .codec
                .select(value.encoding.as_ref().map(|profile| profile.codec), &server.encoding_capabilities)
            {
                Ok(selected) => selected,
                Err(message) => {
                    sender.send(ControlMessage::Error { message });
                    return true;
                }
            };
            let registry = server.registry.lock().unwrap();
            let window = registry.source(value.window_id).zip(registry.info(value.window_id));
            drop(registry);
            let Some((source, info)) = window else {
                sender.send(ControlMessage::Error { message: text("error.window_unavailable", &[]) });
                return true;
            };
            if info.display_id.is_none() {
                let authorized = info.bundle_id.as_deref().is_some_and(|id| {
                    settings.app_sharing_policy.is_app_allowed(id, peer_device_id, permissions)
                });
                if !authorized {
                    sender.send(ControlMessage::Error { message: text("error.permission_denied", &[]) });
                    return true;
                }
            }
            if let (Source::Window(_), Some(watcher)) = (source, &streams.auto_open) {
                watcher.book.lock().unwrap().undecline(value.window_id);
            }
            if info.is_minimized == Some(true)
                && let Source::Window(hwnd) = source
            {
                let state = session_state::current();
                if !state.accepts_input() || !window::restore_minimized(window::hwnd(hwnd)) {
                    sender.send(ControlMessage::Error { message: text("error.window_unavailable", &[]) });
                    return true;
                }
            }
            // Restoration changes geometry. Recheck the registry identity after calling into another app, without its mutex held.
            let registry = server.registry.lock().unwrap();
            let info = registry
                .source(value.window_id)
                .filter(|current| *current == source)
                .and_then(|_| registry.info(value.window_id));
            drop(registry);
            let Some(mut info) = info else {
                sender.send(ControlMessage::Error { message: text("error.window_unavailable", &[]) });
                return true;
            };
            if let Source::Window(hwnd) = source {
                info.close_button_bounds = window::close_button_bounds(window::hwnd(hwnd), &info).map(Box::new);
            }
            let context = Context {
                table: table.clone(),
                server: server.clone(),
                outbox: sender.clone(),
                frame_rate: dm_core::encoding_policy::frame_rate(
                    value.encoding.as_ref().map(|profile| profile.max_frame_rate),
                    settings.max_frame_rate,
                ) as u32,
                encoding: selected,
                client_scale: value.client_scale,
                priority: value.priority,
                accepts_video_canvas: streams.accepts_video_canvas,
                max_video_size: streams.max_video_size,
                consent: streams.consent.clone(),
            };
            let window_id = value.window_id;
            let described = server.clone();
            let describe: stream::Describe = Arc::new(move || {
                let (current_source, mut info) = {
                    let registry = described.registry.lock().unwrap();
                    (registry.source(window_id)?, registry.info(window_id)?)
                };
                if current_source != source {
                    return None;
                }
                if let Source::Window(hwnd) = current_source {
                    info.close_button_bounds = window::close_button_bounds(window::hwnd(hwnd), &info).map(Box::new);
                }
                Some(info)
            });
            if let Err(error) = context.open(source, info, describe, None) {
                log!("cannot show window {window_id}: {error}");
                sender.send(ControlMessage::Error {
                    message: text("error.show_window", &[("error", error.to_string())]),
                });
            }
        }
        ControlMessage::CloseStream { stream_id } => {
            let closed = table.take_with_children(*stream_id);
            if let Some(watcher) = &streams.auto_open {
                let mut book = watcher.book.lock().unwrap();
                for stream in closed.iter().filter(|stream| stream.parent.is_none()) {
                    watcher.forget_stream(stream.id);
                    if let Source::Window(_) = stream.source() {
                        book.decline(stream.window_id);
                    }
                }
            }
            if !closed.is_empty()
                && let Some(injector) = &streams.injector
            {
                injector.release_all();
                for stream in &closed {
                    injector.track_caret(stream.id, None);
                    injector.invalidate_elements(stream.id);
                }
            }
            for stream in closed {
                if let Some(controls) = &streams.controls {
                    controls.end_stream(stream.id);
                }
                if let Some(gamepad) = &streams.gamepad {
                    gamepad.stream_closed(stream.id);
                }
                stream.stop();
            }
        }
        ControlMessage::Input { stream_id, event } => {
            if !permissions.permits_action(DeviceAction::Control) {
                return true;
            }
            let yield_to_local = server.settings.read().unwrap().yield_to_local_input;
            if let (Some(position), Some(controls)) = (event_position(event), &streams.controls) {
                controls.note_pointer_input(*stream_id, position);
            }
            if let (Some((target, focus)), Some(injector)) =
                (table.with(*stream_id, |stream| (stream.source(), stream.focus())), &streams.injector)
            {
                injector.input(target, focus, *stream_id, event.clone(), permissions.input_mode, yield_to_local);
            }
        }
        ControlMessage::ProbeDragOut { stream_id, drag_id, position } => {
            let is_allowed = server.settings.read().unwrap().allows_file_transfer
                && permissions.permits_action(DeviceAction::FileTransfer);
            match (is_allowed, table.with(*stream_id, |stream| stream.source()), &streams.injector) {
                (true, Some(target), Some(injector)) => injector.probe_drag_out(target, *drag_id, *position),
                _ => sender.send(ControlMessage::DragOutOffer { drag_id: *drag_id, items: None }),
            }
        }
        ControlMessage::RequestDragOut { drag_id } => {
            if !permissions.permits_action(DeviceAction::FileTransfer) {
                return true;
            }
            if let (Some(injector), Some(transfers)) = (&streams.injector, &streams.transfers) {
                let (offers, drag_id) = (transfers.offers(), *drag_id);
                injector.request_drag_out(
                    drag_id,
                    Box::new(move |paths| {
                        if let Some(paths) = paths {
                            offers.offer(paths, FilePurpose::DragOut { drag_id });
                        }
                    }),
                );
            }
        }
        ControlMessage::EndDragOut { drag_id } => {
            if let Some(injector) = &streams.injector {
                injector.end_drag_out(*drag_id);
            }
        }
        ControlMessage::RequestScreenshot { stream_id, request_id } => {
            if !permissions.permits_action(DeviceAction::View) {
                sender.send(ControlMessage::ScreenshotFailed {
                    request_id: *request_id,
                    reason: text("error.permission_denied", &[]),
                });
                return true;
            }
            match (table.with(*stream_id, |stream| stream.source()), &streams.transfers) {
                (Some(source), Some(transfers)) => {
                    take_screenshot(source, *request_id, transfers.offers(), sender.clone())
                }
                _ => sender.send(ControlMessage::ScreenshotFailed {
                    request_id: *request_id,
                    reason: text("screenshot.unavailable", &[]),
                }),
            }
        }
        ControlMessage::SetCaretTracking { stream_id, is_enabled } => {
            if let Some(injector) = &streams.injector {
                let target = if *is_enabled { table.with(*stream_id, |stream| stream.source()) } else { None };
                injector.track_caret(*stream_id, target);
            }
        }
        ControlMessage::FocusWindow { stream_id } => {
            if !permissions.permits_action(DeviceAction::Control) {
                return true;
            }
            let yield_to_local = server.settings.read().unwrap().yield_to_local_input;
            if let Some(controls) = &streams.controls {
                controls.note_chosen(*stream_id);
            }
            if let (Some(target), Some(injector)) = (table.with(*stream_id, |stream| stream.focus()), &streams.injector)
            {
                injector.focus(target, *stream_id, permissions.input_mode, yield_to_local);
            }
        }
        ControlMessage::RequestMenuBar { stream_id } => {
            if !permissions.permits_action(DeviceAction::View) {
                return true;
            }
            if let Some(injector) = &streams.injector {
                injector.request_menu_bar(*stream_id);
            }
        }
        ControlMessage::RefreshMenu { stream_id, path } | ControlMessage::PressMenuItem { stream_id, path } => {
            let is_press = matches!(message, ControlMessage::PressMenuItem { .. });
            let required = if is_press { DeviceAction::Control } else { DeviceAction::View };
            if !permissions.permits_action(required) {
                return true;
            }
            let yield_to_local = server.settings.read().unwrap().yield_to_local_input;
            if let Some(injector) = &streams.injector {
                injector.menu(*stream_id, path.clone(), is_press, permissions.input_mode, yield_to_local);
            }
        }
        ControlMessage::RequestElements { stream_id, request_id, query } => {
            if !permissions.permits_action(DeviceAction::View) {
                sender.send(ControlMessage::ElementsFailed {
                    request_id: *request_id,
                    reason: text("error.permission_denied", &[]),
                });
                return true;
            }
            match (table.with(*stream_id, |stream| stream.source()), &streams.injector) {
                (Some(target), Some(injector)) => injector.elements(*stream_id, *request_id, target, query.clone()),
                _ => sender.send(ControlMessage::ElementsFailed {
                    request_id: *request_id,
                    reason: "Stream is not open".to_string(),
                }),
            }
        }
        ControlMessage::RequestLogs { request_id, query } => {
            let request_id = *request_id;
            sender.send(match crate::win::log::recent(query) {
                Ok(selection) => ControlMessage::Logs { request_id, lines: selection.lines, truncated: selection.truncated },
                Err(reason) => ControlMessage::LogsFailed { request_id, reason },
            });
        }
        ControlMessage::PerformElementAction { stream_id, request_id, generation, element_id, action } => {
            if !permissions.permits_action(DeviceAction::Control) {
                sender.send(ControlMessage::ElementActionResult {
                    request_id: *request_id,
                    error: Some(text("error.permission_denied", &[])),
                });
                return true;
            }
            let yield_to_local = server.settings.read().unwrap().yield_to_local_input;
            match (table.with(*stream_id, |stream| (stream.focus(), stream.source())), &streams.injector) {
                (Some((focus, target)), Some(injector)) => {
                    injector.element_action(
                        *stream_id,
                        *request_id,
                        focus,
                        target,
                        *generation,
                        *element_id,
                        action.clone(),
                        permissions.input_mode,
                        yield_to_local,
                    );
                }
                _ => sender.send(ControlMessage::ElementActionResult {
                    request_id: *request_id,
                    error: Some("Stream is not open".to_string()),
                }),
            }
        }
        ControlMessage::ResizeWindow { stream_id, size } => {
            if !permissions.permits_action(DeviceAction::Control) {
                return true;
            }
            table.with(*stream_id, |stream| stream.resize(*size));
        }
        ControlMessage::SetWindowMinimized { stream_id, is_minimized } => {
            if !permissions.permits_action(DeviceAction::Control) {
                return true;
            }
            let state = session_state::current();
            if !*is_minimized && !state.accepts_input() {
                return true;
            }
            table.with(*stream_id, |stream| stream.set_minimized(*is_minimized));
        }
        ControlMessage::CloseWindow { stream_id } => {
            if !permissions.permits_action(DeviceAction::Control) {
                return true;
            }
            table.with(*stream_id, |stream| stream.close_window());
        }
        ControlMessage::FrameAck { stream_id, frame_sequence } => {
            table.with(*stream_id, |stream| stream.acknowledge(*frame_sequence));
        }
        ControlMessage::RequestKeyFrame { stream_id } => {
            table.with(*stream_id, |stream| stream.request_key_frame());
        }
        ControlMessage::SetStreamPreferences { stream_id, client_scale, priority } => {
            // Dialogs follow their window's preferences.
            table.with_family(*stream_id, |stream| stream.set_preferences(*client_scale, *priority));
        }
        ControlMessage::SetStreamActivity { stream_id, activity } => {
            // Dialogs follow their window's activity.
            table.with_family(*stream_id, |stream| stream.set_activity(*activity));
            if let Some(controls) = &streams.controls {
                controls.set_active(*stream_id, *activity == StreamActivity::Active);
            }
        }
        _ => return false,
    }
    true
}

/// Captures one frame of `source` at its own size on a thread of its own (a Direct3D device and a capture session
/// are made for it) and hands the PNG to the file transfers.
fn take_screenshot(source: Source, request_id: u32, offers: Offers, sender: Outbox) {
    let _ = thread::Builder::new().name("screenshot".into()).spawn(move || {
        let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
        match Thumbnailer::new().and_then(|thumbnailer| thumbnailer.png(source)) {
            Ok(png) => offers.offer_screenshot(png, request_id),
            Err(error) => {
                log!("no picture for request {request_id}: {error}");
                sender.send(ControlMessage::ScreenshotFailed {
                    request_id,
                    reason: text("screenshot.failed", &[("error", error.to_string())]),
                });
            }
        }
    });
}

fn no_widgets() -> ControlMessage {
    ControlMessage::WidgetList { value: dm_protocol::WidgetList { generation: 0, widgets: Vec::new() } }
}

fn no_widget_pictures(request: &dm_protocol::WidgetPictureRequest) -> ControlMessage {
    let pictures = request
        .window_ids
        .iter()
        // At most as many as one request may name (`WidgetPictureRequest::MOST_WINDOW_IDS`, as the Mac server's
        // `WidgetBook.entries`): a request naming millions of IDs is not turned into an answer larger than a message may be.
        .take(dm_protocol::WidgetPictureRequest::MOST_WINDOW_IDS)
        .map(|&window_id| dm_protocol::WidgetPicture { window_id, jpeg: None })
        .collect();
    ControlMessage::WidgetPictures { value: dm_protocol::WidgetPictures { generation: 0, pictures } }
}

fn handle(
    message: ControlMessage,
    sender: &Outbox,
    requests: &Sender<Request>,
    permissions: &DevicePermissions,
    peer_device_id: Option<&str>,
) {
    let peer_id = peer_device_id.map(str::to_string);
    let reply = match message {
        ControlMessage::Ping { client_time } => {
            Some(ControlMessage::Pong { client_time, server_time: clock::now_ns() })
        }
        ControlMessage::ListWindows {} => {
            if !permissions.permits_action(DeviceAction::View) {
                Some(ControlMessage::WindowList { value: Vec::new() })
            } else {
                let _ = requests.send(Request::ListWindows { permissions: permissions.clone(), peer_device_id: peer_id });
                None
            }
        }
        ControlMessage::RequestThumbnail { window_id, max_pixel_size } => {
            if permissions.permits_action(DeviceAction::View) {
                let max_pixel_size = dm_core::encoding_policy::thumbnail_pixel_size(max_pixel_size) as u32;
                let _ = requests.send(Request::Thumbnail {
                    window_id,
                    max_pixel_size,
                    permissions: permissions.clone(),
                    peer_device_id: peer_id,
                });
            }
            None
        }
        ControlMessage::CloseRemoteWindow { window_id } => {
            if !permissions.permits_action(DeviceAction::Control) {
                Some(ControlMessage::Error { message: text("error.permission_denied", &[]) })
            } else {
                let _ = requests.send(Request::CloseWindow {
                    window_id,
                    permissions: permissions.clone(),
                    peer_device_id: peer_id,
                });
                None
            }
        }
        ControlMessage::ListApps {} => {
            if !permissions.permits_action(DeviceAction::View) {
                Some(ControlMessage::AppList { value: Vec::new() })
            } else {
                let _ = requests.send(Request::ListApps { permissions: permissions.clone(), peer_device_id: peer_id });
                None
            }
        }
        ControlMessage::LaunchApp { bundle_id } => {
            if !is_valid_app_identifier(&bundle_id)
                || !permissions.permits_action(DeviceAction::Launch)
                || !permissions.permits_app(&bundle_id)
            {
                Some(ControlMessage::Error { message: text("error.permission_denied", &[]) })
            } else {
                let _ = requests.send(Request::LaunchApp {
                    bundle_id,
                    permissions: permissions.clone(),
                    peer_device_id: peer_id,
                });
                None
            }
        }
        ControlMessage::QuitApp { bundle_id } => {
            if !is_valid_app_identifier(&bundle_id) || !permissions.permits_action(DeviceAction::Control) {
                Some(ControlMessage::Error { message: text("error.permission_denied", &[]) })
            } else {
                let _ = requests.send(Request::QuitApp {
                    bundle_id,
                    permissions: permissions.clone(),
                    peer_device_id: peer_id,
                });
                None
            }
        }
        ControlMessage::RequestAppIcon { bundle_id } => {
            if is_valid_app_identifier(&bundle_id) && permissions.permits_action(DeviceAction::View) {
                let _ = requests.send(Request::AppIcon {
                    bundle_id,
                    permissions: permissions.clone(),
                    peer_device_id: peer_id,
                });
            }
            None
        }
        ControlMessage::OpenNotification { id, app_id } => {
            if !permissions.permits_action(DeviceAction::Control) {
                Some(ControlMessage::NotificationOpened { id, window_id: None })
            } else {
                let _ = requests.send(Request::OpenNotification { id, app_id });
                None
            }
        }
        // Windows 11 has no desktop widgets (only the Widgets board), so the server lists none and pictures none (G-102).
        // It does not offer the `widgets` capability either; these answers keep a client that asks anyway connected.
        ControlMessage::ListWidgets {} => Some(no_widgets()),
        ControlMessage::RequestWidgetPictures { value } => Some(no_widget_pictures(&value)),
        ControlMessage::UnlockScreen { .. } => {
            if !permissions.permits_action(DeviceAction::Control) {
                Some(ControlMessage::Error { message: text("error.permission_denied", &[]) })
            } else {
                Some(ControlMessage::Error { message: text("error.unlock", &[]) })
            }
        }
        // `SetKeyboardType` (protocol 26) is left to this arm on purpose: the Windows server types virtual keys and scan
        // codes, not a layout of its own, so the keyboard type of the client's keyboard means nothing here.
        // Other stream messages without streams: nothing to do.
        _ => None,
    };
    if let Some(reply) = reply {
        sender.send(reply);
    }
}

/// Lets a client in with the pairing code or the six digits "Pair with Code" shows (G-94); `Ok(true)` for the latter.
/// Neither code is ever logged. Cryptographically identified revoked devices are refused immediately.
fn check_hello(
    server: &Server,
    hello: &Hello,
    peer: SocketAddr,
    peer_identity: Option<&PeerIdentity>,
) -> Result<bool, String> {
    if hello.protocol_version != PROTOCOL_VERSION {
        return Err(text(
            "error.protocol",
            &[("server", PROTOCOL_VERSION.to_string()), ("client", hello.protocol_version.to_string())],
        ));
    }
    if let Some(identity) = peer_identity
        && server.trusted_devices.read().unwrap().is_revoked(&identity.device_id)
    {
        return Err(text("error.device_revoked", &[]));
    }
    // Any program of the user can read the pairing code and connect from this PC; it could then answer User Account Control
    // prompts for itself (W-136, the user's decision).
    // The loopback tests are such connections, and the PC they run on may have the permission: they go without this check.
    if !cfg!(test) && dm_win::elevated_permission::is_allowed() && dm_core::address::is_own(peer.ip()) {
        return Err(text("error.own_pc", &[]));
    }
    let is_short_code = dm_core::one_time_pairing_code::is_short_code(&hello.pairing_code);
    let settings = server.settings.read().unwrap().clone();
    if is_short_code {
        // Network/Tailscale check first: a peer it refuses must not use up the shown code or count towards its lock
        // (G-94). The check itself takes the code at once, so two clients cannot both pass with it.
        server.authorizer.check_peer(peer.ip(), &settings)?;
        let outcome = server.one_time_code.check(&hello.pairing_code);
        if outcome != dm_core::one_time_pairing_code::Outcome::Accepted {
            log!("{peer}: six-digit code from {}: {outcome:?}", hello.device_name);
            return Err(text(crate::one_time_code::refusal_key(outcome), &[]));
        }
        return Ok(true);
    }
    if !dm_core::pairing::matches(&hello.pairing_code, &server.pairing_code.read().unwrap()) {
        return Err(text("error.pairing", &[]));
    }
    server.authorizer.check_peer(peer.ip(), &settings)?;
    Ok(false)
}

/// `has_virtual_gamepad`: ViGEmBus answered when this client said hello. `is_short_code`: the client came in with the
/// six digits, so it gets the pairing code to keep (G-94).
fn hello_ack(server: &Server, has_virtual_gamepad: bool, is_short_code: bool) -> ControlMessage {
    let settings = server.settings.read().unwrap();
    // The rule shared with the Mac server (G-75 2-6, `server/capabilities.json`).
    let capabilities =
        dm_core::capabilities::offered(ServerPlatform::Windows, settings.allows_file_transfer, has_virtual_gamepad);
    ControlMessage::HelloAck {
        value: HelloAck {
            protocol_version: PROTOCOL_VERSION,
            server_id: settings.server_id,
            server_name: settings.display_name(&server.computer_name),
            default_encoding: settings.encoding(&server.encoding_capabilities),
            supported_codecs: server.encoding_capabilities.supported_codecs(),
            server_platform: Some(ServerPlatform::Windows),
            capabilities: Some(capabilities),
            server_instance_id: Some(server.instance_id),
            server_build: Some(server.build.clone()),
            pairing_code: is_short_code.then(|| server.pairing_code.read().unwrap().clone()),
            supports_controls_only: Some(true),
        },
    }
}

/// `sessionState` right away and then whenever it changes, checked once a second while the connection lasts. The
/// virtual pad is told too: it holds nothing while the screen is locked, the session is not on the console or a
/// secure desktop is shown (`dm_core::gamepad::is_blocked`). The state also says whether this client can control
/// administrator windows and User Account Control prompts once its user agreed (W-136, `elevated_input::is_offered`), never
/// a connection of the PC's own (`is_own_pc`).
fn watch_session_state(
    sender: Outbox,
    watching: Arc<std::sync::atomic::AtomicBool>,
    gamepad: Option<Sender<gamepad::Message>>,
    elevated: ElevatedSwitch,
    is_own_pc: bool,
) {
    let _ = thread::Builder::new().name("session state".into()).spawn(move || {
        let mut last: Option<RemoteSessionState> = None;
        let mut helper = HelperPresence::default();
        while watching.load(Ordering::Relaxed) {
            let mut state = session_state::current();
            let is_offered = !is_own_pc && dm_win::elevated_input::is_offered(&mut helper);
            state.is_elevated_input_allowed = is_offered.then_some(true);
            // Before the client is told, so that its answer counts.
            elevated.offer(is_offered);
            if last.as_ref() != Some(&state) {
                if last.is_some() {
                    log!(
                        "session state: locked {}, connected {}, secure desktop {}, elevated input allowed {}",
                        state.is_screen_locked,
                        state.is_on_console,
                        state.is_secure_desktop_active == Some(true),
                        state.is_elevated_input_allowed == Some(true)
                    );
                }
                sender.send(ControlMessage::SessionState { value: state.clone() });
                if let Some(gamepad) = &gamepad {
                    let _ = gamepad.send(gamepad::Message::Blocked(gamepad::is_blocked(&state)));
                }
                last = Some(state);
            }
            thread::sleep(Duration::from_secs(1));
        }
    });
}

/// Sends an error, then closes, as the Mac server does before it is authenticated.
fn reject(sender: &Outbox, text: &str) {
    sender.send(ControlMessage::Error { message: text.into() });
    thread::sleep(Duration::from_millis(100));
    sender.close();
}

fn start_worker(server: Arc<Server>, sender: Outbox) -> Sender<Request> {
    let (requests, receiver) = mpsc::channel::<Request>();
    let _ = thread::Builder::new().name("session worker".into()).spawn(move || {
        let _runtime = match crate::win::runtime::Mta::new() {
            Ok(runtime) => runtime,
            Err(error) => {
                log!("cannot initialize session worker: {error}");
                sender.close();
                return;
            }
        };
        let thumbnailer = Thumbnailer::new().map_err(|error| log!("no device for thumbnails: {error}")).ok();
        // The last app list, for icons (the client asks for each app's icon after the list).
        let mut apps: Vec<App> = Vec::new();
        for request in receiver {
            #[cfg(test)]
            if server.registry.lock().unwrap().test_process_id.is_some()
                && matches!(&request, Request::ListApps { .. } | Request::LaunchApp { .. } | Request::QuitApp { .. } | Request::AppIcon { .. } | Request::OpenNotification { .. })
            {
                // The live codec fixture offers only its synthetic sample windows, never installed applications.
                apps.clear();
                if matches!(&request, Request::ListApps { .. }) {
                    sender.send(ControlMessage::AppList { value: vec![] });
                } else if !matches!(&request, Request::AppIcon { .. }) {
                    sender.send(ControlMessage::Error { message: "application operations disabled in codec QA".into() });
                }
                continue;
            }
            match request {
                Request::ListWindows { permissions, peer_device_id } => {
                    let policy = server.settings.read().unwrap().app_sharing_policy.clone();
                    let windows: Vec<WindowInfo> = server
                        .registry
                        .lock()
                        .unwrap()
                        .list()
                        .into_iter()
                        .filter(|w| {
                            w.display_id.is_some()
                                || w.bundle_id.as_deref().is_some_and(|id| {
                                    policy.is_app_allowed(id, peer_device_id.as_deref(), &permissions)
                                })
                        })
                        .collect();
                    sender.send(ControlMessage::WindowList { value: windows });
                }
                Request::Thumbnail { window_id, max_pixel_size, permissions, peer_device_id } => {
                    let (source, info) = {
                        let registry = server.registry.lock().unwrap();
                        (registry.source(window_id), registry.info(window_id))
                    };
                    let (Some(source), Some(info), Some(thumbnailer)) = (source, info, &thumbnailer) else { continue };
                    if info.display_id.is_none() {
                        let policy = server.settings.read().unwrap().app_sharing_policy.clone();
                        let allowed = info.bundle_id.as_deref().is_some_and(|id| {
                            policy.is_app_allowed(id, peer_device_id.as_deref(), &permissions)
                        });
                        if !allowed {
                            continue;
                        }
                    }
                    match thumbnailer.jpeg(source, max_pixel_size) {
                        Ok(jpeg) => sender.send(ControlMessage::Thumbnail { window_id, jpeg }),
                        Err(error) => log!("no thumbnail for window {window_id}: {error}"),
                    }
                }
                Request::CloseWindow { window_id, permissions, peer_device_id } => {
                    let policy = server.settings.read().unwrap().app_sharing_policy.clone();
                    let authorized = server.registry.lock().unwrap().info(window_id).is_some_and(|info| {
                        info.display_id.is_some()
                            || info.bundle_id.as_deref().is_some_and(|id| {
                                policy.is_app_allowed(id, peer_device_id.as_deref(), &permissions)
                            })
                    });
                    if !authorized {
                        sender.send(ControlMessage::Error { message: text("error.permission_denied", &[]) });
                        continue;
                    }
                    server.registry.lock().unwrap().close(window_id);
                    thread::sleep(Duration::from_millis(500));
                    let windows: Vec<WindowInfo> = server
                        .registry
                        .lock()
                        .unwrap()
                        .list()
                        .into_iter()
                        .filter(|w| {
                            w.display_id.is_some()
                                || w.bundle_id.as_deref().is_some_and(|id| {
                                    policy.is_app_allowed(id, peer_device_id.as_deref(), &permissions)
                                })
                        })
                        .collect();
                    sender.send(ControlMessage::WindowList { value: windows });
                }
                Request::ListApps { permissions, peer_device_id } => {
                    let (policy, custom_apps) = {
                        let s = server.settings.read().unwrap();
                        (s.app_sharing_policy.clone(), s.custom_shared_apps.clone())
                    };
                    let windows = server.registry.lock().unwrap().list();
                    apps = apps::list_with_catalog(&windows, &custom_apps, &policy)
                        .into_iter()
                        .filter(|app| policy.is_app_allowed(&app.identity.id, peer_device_id.as_deref(), &permissions))
                        .collect();
                    sender.send(ControlMessage::AppList { value: apps.iter().map(App::launchable).collect() });
                }
                Request::LaunchApp { bundle_id, permissions, peer_device_id } => {
                    let (policy, custom_apps) = {
                        let s = server.settings.read().unwrap();
                        (s.app_sharing_policy.clone(), s.custom_shared_apps.clone())
                    };
                    if !is_valid_app_identifier(&bundle_id)
                        || !policy.is_launch_allowed(&bundle_id, peer_device_id.as_deref(), &permissions)
                    {
                        sender.send(ControlMessage::Error { message: text("error.permission_denied", &[]) });
                        continue;
                    }
                    let windows = server.registry.lock().unwrap().list();
                    apps = apps::list_with_catalog(&windows, &custom_apps, &policy);
                    match apps.iter().find(|app| app.identity.id.eq_ignore_ascii_case(&bundle_id)) {
                        Some(app) if apps::launch(&app.identity) => {
                            log!("launched {}", app.identity.id);
                            wait_for_window(server.clone(), sender.clone(), app.identity.id.clone(), windows);
                        }
                        Some(_) => sender.send(ControlMessage::Error { message: text("error.start_app", &[]) }),
                        None => sender.send(ControlMessage::Error { message: text("error.app_unavailable", &[]) }),
                    }
                }
                Request::QuitApp { bundle_id, permissions, peer_device_id } => {
                    let (policy, custom_apps) = {
                        let s = server.settings.read().unwrap();
                        (s.app_sharing_policy.clone(), s.custom_shared_apps.clone())
                    };
                    if !policy.is_app_allowed(&bundle_id, peer_device_id.as_deref(), &permissions) {
                        sender.send(ControlMessage::Error { message: text("error.permission_denied", &[]) });
                        continue;
                    }
                    let windows = server.registry.lock().unwrap().list();
                    let ids: Vec<u32> = windows
                        .iter()
                        .filter(|window| window.bundle_id.as_deref().is_some_and(|id| id.eq_ignore_ascii_case(&bundle_id)))
                        .map(|window| window.window_id)
                        .collect();
                    if ids.is_empty() {
                        sender.send(ControlMessage::Error { message: text("error.no_windows", &[]) });
                        continue;
                    }
                    // As its close buttons: the app may ask to save first.
                    for id in ids {
                        server.registry.lock().unwrap().close(id);
                    }
                    thread::sleep(Duration::from_secs(1));
                    let all_windows = server.registry.lock().unwrap().list();
                    let filtered_windows: Vec<WindowInfo> = all_windows
                        .iter()
                        .filter(|w| {
                            w.display_id.is_some()
                                || w.bundle_id.as_deref().is_some_and(|id| {
                                    policy.is_app_allowed(id, peer_device_id.as_deref(), &permissions)
                                })
                        })
                        .cloned()
                        .collect();
                    apps = apps::list_with_catalog(&all_windows, &custom_apps, &policy)
                        .into_iter()
                        .filter(|app| policy.is_app_allowed(&app.identity.id, peer_device_id.as_deref(), &permissions))
                        .collect();
                    sender.send(ControlMessage::WindowList { value: filtered_windows });
                    sender.send(ControlMessage::AppList { value: apps.iter().map(App::launchable).collect() });
                }
                Request::OpenNotification { id, app_id } => {
                    open_notification(server.clone(), sender.clone(), id, app_id)
                }
                Request::AppIcon { bundle_id, permissions, peer_device_id } => {
                    let (policy, custom_apps) = {
                        let s = server.settings.read().unwrap();
                        (s.app_sharing_policy.clone(), s.custom_shared_apps.clone())
                    };
                    if !policy.is_app_allowed(&bundle_id, peer_device_id.as_deref(), &permissions) {
                        sender.send(ControlMessage::AppIcon { bundle_id, png: None });
                        continue;
                    }
                    if !apps.iter().any(|app| app.identity.id.eq_ignore_ascii_case(&bundle_id)) {
                        let windows = server.registry.lock().unwrap().list();
                        apps = apps::list_with_catalog(&windows, &custom_apps, &policy);
                    }
                    let identity = apps
                        .iter()
                        .find(|app| app.identity.id.eq_ignore_ascii_case(&bundle_id))
                        .map(|app| app.identity.clone())
                        .or_else(|| notifications::forwarded_package(&bundle_id));
                    let png = identity.as_ref().and_then(apps::icon_png);
                    sender.send(ControlMessage::AppIcon { bundle_id, png });
                }
            }
        }
    });
    requests
}

/// `appLaunched` with the app's first new window (after a second also one it had), or none after 15 s
/// (`AppLauncher` on the Mac).
fn wait_for_window(server: Arc<Server>, sender: Outbox, bundle_id: String, before: Vec<WindowInfo>) {
    let had: Vec<u32> = before
        .iter()
        .filter(|window| window.bundle_id.as_deref() == Some(bundle_id.as_str()))
        .map(|window| window.window_id)
        .collect();
    let _ = thread::Builder::new().name("launch".into()).spawn(move || {
        let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
        let started = std::time::Instant::now();
        let mut window_id = None;
        while window_id.is_none() && started.elapsed() < Duration::from_secs(15) {
            thread::sleep(Duration::from_millis(250));
            let windows = server.registry.lock().unwrap().list();
            let of_app = || windows.iter().filter(|window| window.bundle_id.as_deref() == Some(bundle_id.as_str()));
            window_id = of_app()
                .find(|window| !had.contains(&window.window_id))
                .or_else(|| of_app().find(|_| started.elapsed() >= Duration::from_secs(1)))
                .map(|window| window.window_id);
        }
        sender.send(ControlMessage::AppLaunched { bundle_id, window_id });
    });
}

/// `notificationOpened` with the front window of the notification's app. It waits for the app, so it has a thread of
/// its own and leaves the worker free for thumbnails.
fn open_notification(server: Arc<Server>, sender: Outbox, id: u32, app_id: Option<String>) {
    if !server.settings.read().unwrap().forwards_notifications {
        sender.send(ControlMessage::NotificationOpened { id, window_id: None });
        return;
    }
    let _ = thread::Builder::new().name("open notification".into()).spawn(move || {
        let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
        let window_id = crate::win::notifications::open(&server.registry, id, app_id.as_deref());
        log!("notification {id} opened window {window_id:?}");
        sender.send(ControlMessage::NotificationOpened { id, window_id });
    });
}

enum ReadError {
    Io(io::Error),
    Frame(FrameError),
    Crypto(SecureChannelError),
}

fn read_message(
    reader: &mut TransportReader<TcpStream>,
    pending_header: &mut Option<[u8; HEADER_SIZE]>,
) -> Result<WireMessage, ReadError> {
    match reader {
        TransportReader::Plain(stream) => {
            let header = match pending_header.take() {
                Some(header) => header,
                None => {
                    let mut header = [0u8; HEADER_SIZE];
                    stream.read_exact(&mut header).map_err(ReadError::Io)?;
                    header
                }
            };
            let (kind, length) = dm_protocol::parse_header(&header).map_err(ReadError::Frame)?;
            let mut payload = vec![0u8; length];
            stream.read_exact(&mut payload).map_err(ReadError::Io)?;
            dm_protocol::decode(kind, &payload).map_err(ReadError::Frame)
        }
        TransportReader::Encrypted(enc) => {
            let frame = enc.read_record().map_err(|error| match error {
                SecureChannelError::Io(io_err) => ReadError::Io(io_err),
                other => ReadError::Crypto(other),
            })?;
            if frame.len() < HEADER_SIZE {
                return Err(ReadError::Io(io::ErrorKind::UnexpectedEof.into()));
            }
            let header: [u8; HEADER_SIZE] = frame[..HEADER_SIZE].try_into().unwrap();
            let (kind, length) = dm_protocol::parse_header(&header).map_err(ReadError::Frame)?;
            if frame.len() != HEADER_SIZE + length {
                return Err(ReadError::Io(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "decrypted record length does not match frame header",
                )));
            }
            dm_protocol::decode(kind, &frame[HEADER_SIZE..]).map_err(ReadError::Frame)
        }
    }
}
