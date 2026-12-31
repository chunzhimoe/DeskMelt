//! Sending on a connection from any thread: the session's reader, its worker, the streams' capture and encoder threads.
//! Supports both legacy plaintext sockets and `EAPP\x01` encrypted `ChaCha20-Poly1305` streams transparently.

use std::io::ErrorKind;
use std::net::{Shutdown, TcpStream};
use std::sync::{Arc, Mutex};

use dm_core::secure_channel::{EncryptedWriter, SecureChannelError, TransportWriter};
use dm_protocol::{ControlMessage, WireMessage};
use zeroize::Zeroizing;

use crate::log;

/// Sends frames on the connection; any thread may use it.
#[derive(Clone)]
pub struct Outbox {
    pub(super) writer: Arc<Mutex<TransportWriter<TcpStream>>>,
}

impl Outbox {
    pub fn plain(stream: TcpStream) -> Self {
        Self { writer: Arc::new(Mutex::new(TransportWriter::Plain(stream))) }
    }

    pub fn encrypted(stream: TcpStream, send_key: Zeroizing<[u8; 32]>) -> Self {
        Self { writer: Arc::new(Mutex::new(TransportWriter::Encrypted(EncryptedWriter::new(stream, send_key)))) }
    }

    pub fn send(&self, message: ControlMessage) {
        self.send_wire(&WireMessage::Control(message));
    }

    pub fn send_wire(&self, message: &WireMessage) {
        match dm_protocol::encode(message) {
            Ok(frame) => {
                let mut writer = self.writer.lock().unwrap();
                if let Err(error) = writer.write_frame(&frame) {
                    // Part of a frame may have gone (a write that timed out): nothing more can be sent on it. Shutting it
                    // down makes the reader thread's read fail, which ends the session.
                    // Only the timeout is logged: once shut down, every later send fails the same way.
                    if matches!(&error, SecureChannelError::Io(io_err) if matches!(io_err.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock)) {
                        log!("a send waited too long, closing the connection: {error}");
                    }
                    let _ = writer.get_ref().shutdown(Shutdown::Both);
                }
            }
            Err(error) => log!("cannot encode a message: {error}"),
        }
    }

    pub fn close(&self) {
        let _ = self.writer.lock().unwrap().get_ref().shutdown(Shutdown::Both);
    }
}
