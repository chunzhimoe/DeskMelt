//! `ServerListener`: binds either a custom IPv4/IPv6 bind address or a dual-stack wildcard socket on the configured
//! port, and enforces `NetworkPolicy` on every accepted connection.

use std::net::{IpAddr, Ipv6Addr, SocketAddr, TcpListener};
use std::sync::Arc;
use std::thread;

use socket2::{Domain, Protocol, Socket, Type};

use super::{Server, session};
use crate::log;

pub fn listen(server: Arc<Server>) -> std::io::Result<()> {
    let port = server.port();
    let (socket, bound_label) = match server.bind_address() {
        Some(IpAddr::V4(v4)) => {
            let socket = Socket::new(Domain::IPV4, Type::STREAM, Some(Protocol::TCP))?;
            socket.bind(&SocketAddr::from((v4, port)).into())?;
            (socket, format!("{v4}:{port}"))
        }
        Some(IpAddr::V6(v6)) => {
            let socket = Socket::new(Domain::IPV6, Type::STREAM, Some(Protocol::TCP))?;
            socket.set_only_v6(!v6.is_unspecified())?;
            socket.bind(&SocketAddr::from((v6, port)).into())?;
            (socket, format!("[{v6}]:{port}"))
        }
        None => {
            let socket = Socket::new(Domain::IPV6, Type::STREAM, Some(Protocol::TCP))?;
            socket.set_only_v6(false)?;
            socket.bind(&SocketAddr::from((Ipv6Addr::UNSPECIFIED, port)).into())?;
            (socket, format!("port {port}"))
        }
    };
    socket.listen(16)?;
    let listener: TcpListener = socket.into();
    let initial_settings = server.settings.read().unwrap().clone();
    server.authorizer.warm_easytier_async(&initial_settings);
    log!(
        "listening on {bound_label} (network mode: {})",
        initial_settings.network_access_mode
    );
    thread::Builder::new().name("listener".into()).spawn(move || {
        for stream in listener.incoming() {
            let stream = match stream {
                Ok(stream) => stream,
                Err(error) => {
                    log!("accept failed: {error}");
                    continue;
                }
            };
            let Ok(peer) = stream.peer_addr() else { continue };
            let settings = server.settings.read().unwrap().clone();
            if !server.authorizer.is_address_allowed(peer.ip(), &settings) {
                let policy = server.authorizer.policy_for(&settings);
                log!(
                    "refused {peer}: not permitted by network policy (mode={}, allowed_cidrs={:?}, dynamic_cidrs={:?})",
                    settings.network_access_mode,
                    policy.allowed_cidrs,
                    policy.dynamic_easytier_cidrs
                );
                continue;
            }
            let server = server.clone();
            let _ = thread::Builder::new()
                .name(format!("session {peer}"))
                .spawn(move || session::run(server, stream, peer));
        }
    })?;
    Ok(())
}
