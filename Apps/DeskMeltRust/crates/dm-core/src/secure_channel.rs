//! Mutually authenticated encrypted transport channel (`DMTransport/SecureChannel.swift` on Apple).
//!
//! Wire protocol (`EAPP\x01`):
//! 1. `ClientHelloSecure` (85 bytes): `magic(5) || client_eph_x25519_pub(32) || client_id_ed25519_pub(32) || client_nonce(16)`
//! 2. `transcript_1 = SHA256("EasyApp-Handshake-v1:" || client_eph_pub || client_id_pub || client_nonce || server_eph_pub || server_id_pub || server_nonce)`
//! 3. `ServerHelloSecure` (149 bytes): `magic(5) || server_eph_x25519_pub(32) || server_id_ed25519_pub(32) || server_nonce(16) || server_sig_ed25519(64)`
//! 4. `transcript_2 = SHA256(transcript_1 || server_sig)`
//! 5. `ClientFinishSecure` (64 bytes): `client_sig_ed25519(64)`
//! 6. `shared = X25519(my_eph_priv, peer_eph_pub)` (all-zero shared secret rejected)
//! 7. `c2s_key = HKDF-SHA256(ikm: shared, salt: transcript_2, info: "EasyApp-c2s-v1", len: 32)`
//!    `s2c_key = HKDF-SHA256(ikm: shared, salt: transcript_2, info: "EasyApp-s2c-v1", len: 32)`
//! 8. Encrypted record: `ciphertext_len: u32 BE` (includes 16-byte Poly1305 tag, max `32 MiB + 16`) followed by
//!    `ChaCha20Poly1305(key, nonce=[0,0,0,0] || counter_u64_be, aad=counter_u64_be || plaintext_len_u32_be)`.

use std::fmt;
use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{ChaCha20Poly1305, Nonce};
use hkdf::Hkdf;
use sha2::{Digest, Sha256};
use x25519_dalek::{PublicKey as X25519PublicKey, StaticSecret as X25519StaticSecret};
use zeroize::Zeroizing;

use crate::device_identity::{DeviceIdentity, derive_device_id, encode_hex, format_fingerprint, verify_signature};

/// 5-byte preamble identifying an EasyApp encrypted session (`EAPP\x01`).
pub const MAGIC: [u8; 5] = [0x45, 0x41, 0x50, 0x50, 0x01];
pub const CLIENT_HELLO_LEN: usize = 85;
pub const SERVER_HELLO_LEN: usize = 149;
pub const CLIENT_FINISH_LEN: usize = 64;
pub const TAG_LEN: usize = 16;
pub const MAX_PLAINTEXT_LEN: usize = 32 * 1024 * 1024;
pub const MAX_CIPHERTEXT_LEN: usize = MAX_PLAINTEXT_LEN + TAG_LEN;

const HANDSHAKE_DOMAIN: &[u8] = b"EasyApp-Handshake-v1:";
const C2S_INFO: &[u8] = b"EasyApp-c2s-v1";
const S2C_INFO: &[u8] = b"EasyApp-s2c-v1";

/// Error returned during handshake or encrypted record framing.
#[derive(Debug)]
pub enum SecureChannelError {
    Io(io::Error),
    HandshakeClosedByPeer,
    RandomFailed(String),
    InvalidMagic,
    InvalidSignature,
    WeakSharedSecret,
    PinnedKeyMismatch { expected: String, actual: String },
    RecordTooLarge { len: usize },
    RecordTooShort { len: usize },
    DecryptFailed,
    EncryptFailed,
    CounterOverflow,
    Closed,
}

impl fmt::Display for SecureChannelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "transport I/O error: {e}"),
            Self::HandshakeClosedByPeer => f.write_str(
                "Server closed the connection during handshake — check the server's Network Access Mode / Allowed Subnets or encryption settings.",
            ),
            Self::RandomFailed(e) => write!(f, "random number generation failed: {e}"),
            Self::InvalidMagic => f.write_str("invalid secure channel preamble"),
            Self::InvalidSignature => f.write_str("peer Ed25519 handshake signature verification failed"),
            Self::WeakSharedSecret => f.write_str("rejected low-order X25519 shared secret"),
            Self::PinnedKeyMismatch { expected, actual } => {
                write!(f, "server identity key mismatch (expected {expected}, got {actual}); possible MITM")
            }
            Self::RecordTooLarge { len } => write!(f, "encrypted record too large ({len} bytes)"),
            Self::RecordTooShort { len } => write!(f, "encrypted record too short ({len} bytes)"),
            Self::DecryptFailed => f.write_str("authenticated decryption failed"),
            Self::EncryptFailed => f.write_str("authenticated encryption failed"),
            Self::CounterOverflow => f.write_str("record nonce counter overflow"),
            Self::Closed => f.write_str("connection closed"),
        }
    }
}

impl std::error::Error for SecureChannelError {}

impl From<io::Error> for SecureChannelError {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}

/// Directional symmetric keys derived from the X25519 shared secret and handshake transcript.
#[derive(Clone)]
pub struct SessionKeys {
    pub c2s_key: Zeroizing<[u8; 32]>,
    pub s2c_key: Zeroizing<[u8; 32]>,
}

/// Result of a completed mutual-authentication handshake.
#[derive(Clone)]
pub struct HandshakeOutcome {
    pub peer_public_key: [u8; 32],
    pub peer_public_key_hex: String,
    pub peer_device_id: String,
    pub peer_fingerprint: String,
    pub transcript_1: [u8; 32],
    pub transcript_2: [u8; 32],
    pub send_key: Zeroizing<[u8; 32]>,
    pub recv_key: Zeroizing<[u8; 32]>,
}

impl fmt::Debug for HandshakeOutcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HandshakeOutcome")
            .field("peer_device_id", &self.peer_device_id)
            .field("peer_fingerprint", &self.peer_fingerprint)
            .finish()
    }
}

/// Computes the public X25519 key for a 32-byte ephemeral private scalar.
pub fn x25519_public_from_private(private_bytes: &[u8; 32]) -> [u8; 32] {
    let secret = X25519StaticSecret::from(*private_bytes);
    X25519PublicKey::from(&secret).to_bytes()
}

/// Performs X25519 key agreement and rejects the all-zero low-order shared secret.
pub fn compute_shared_secret(
    my_eph_priv: &[u8; 32],
    peer_eph_pub: &[u8; 32],
) -> Result<Zeroizing<[u8; 32]>, SecureChannelError> {
    let secret = X25519StaticSecret::from(*my_eph_priv);
    let peer = X25519PublicKey::from(*peer_eph_pub);
    let shared = Zeroizing::new(secret.diffie_hellman(&peer).to_bytes());
    if shared.iter().all(|&b| b == 0) {
        return Err(SecureChannelError::WeakSharedSecret);
    }
    Ok(shared)
}

/// `SHA256("EasyApp-Handshake-v1:" || client_eph_pub || client_id_pub || client_nonce || server_eph_pub || server_id_pub || server_nonce)`.
pub fn compute_transcript_1(
    client_eph_pub: &[u8; 32],
    client_id_pub: &[u8; 32],
    client_nonce: &[u8; 16],
    server_eph_pub: &[u8; 32],
    server_id_pub: &[u8; 32],
    server_nonce: &[u8; 16],
) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(HANDSHAKE_DOMAIN);
    hasher.update(client_eph_pub);
    hasher.update(client_id_pub);
    hasher.update(client_nonce);
    hasher.update(server_eph_pub);
    hasher.update(server_id_pub);
    hasher.update(server_nonce);
    hasher.finalize().into()
}

/// `SHA256(transcript_1 || server_sig)`.
pub fn compute_transcript_2(transcript_1: &[u8; 32], server_sig: &[u8; 64]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(transcript_1);
    hasher.update(server_sig);
    hasher.finalize().into()
}

/// Derives `c2s_key` and `s2c_key` using HKDF-SHA256 (`ikm = shared`, `salt = transcript_2`).
// parity: P-secure-channel
pub fn derive_session_keys(shared: &[u8; 32], transcript_2: &[u8; 32]) -> SessionKeys {
    let hk = Hkdf::<Sha256>::new(Some(transcript_2), shared);
    let mut c2s = Zeroizing::new([0u8; 32]);
    let mut s2c = Zeroizing::new([0u8; 32]);
    hk.expand(C2S_INFO, &mut *c2s).expect("32-byte HKDF output always valid");
    hk.expand(S2C_INFO, &mut *s2c).expect("32-byte HKDF output always valid");
    SessionKeys { c2s_key: c2s, s2c_key: s2c }
}

fn record_nonce(counter: u64) -> [u8; 12] {
    let mut nonce = [0u8; 12];
    nonce[4..12].copy_from_slice(&counter.to_be_bytes());
    nonce
}

fn record_aad(counter: u64, plaintext_len: u32) -> [u8; 12] {
    let mut aad = [0u8; 12];
    aad[..8].copy_from_slice(&counter.to_be_bytes());
    aad[8..12].copy_from_slice(&plaintext_len.to_be_bytes());
    aad
}

/// Seals a plaintext payload into a length-prefixed ChaCha20-Poly1305 record:
/// `ciphertext_len(u32 BE) || ciphertext || tag(16)`.
pub fn seal_record(key: &[u8; 32], counter: u64, plaintext: &[u8]) -> Result<Vec<u8>, SecureChannelError> {
    if plaintext.len() > MAX_PLAINTEXT_LEN {
        return Err(SecureChannelError::RecordTooLarge { len: plaintext.len() + TAG_LEN });
    }
    let cipher = ChaCha20Poly1305::new(key.into());
    let nonce_bytes = record_nonce(counter);
    let aad = record_aad(counter, plaintext.len() as u32);
    let ciphertext = cipher
        .encrypt(Nonce::from_slice(&nonce_bytes), Payload { msg: plaintext, aad: &aad })
        .map_err(|_| SecureChannelError::EncryptFailed)?;
    let mut framed = Vec::with_capacity(4 + ciphertext.len());
    framed.extend_from_slice(&(ciphertext.len() as u32).to_be_bytes());
    framed.extend_from_slice(&ciphertext);
    Ok(framed)
}

/// Opens a ChaCha20-Poly1305 record body (`ciphertext || tag`, without the 4-byte length prefix).
pub fn open_record(key: &[u8; 32], counter: u64, ciphertext_with_tag: &[u8]) -> Result<Vec<u8>, SecureChannelError> {
    if ciphertext_with_tag.len() < TAG_LEN {
        return Err(SecureChannelError::RecordTooShort { len: ciphertext_with_tag.len() });
    }
    if ciphertext_with_tag.len() > MAX_CIPHERTEXT_LEN {
        return Err(SecureChannelError::RecordTooLarge { len: ciphertext_with_tag.len() });
    }
    let plaintext_len = (ciphertext_with_tag.len() - TAG_LEN) as u32;
    let cipher = ChaCha20Poly1305::new(key.into());
    let nonce_bytes = record_nonce(counter);
    let aad = record_aad(counter, plaintext_len);
    cipher
        .decrypt(Nonce::from_slice(&nonce_bytes), Payload { msg: ciphertext_with_tag, aad: &aad })
        .map_err(|_| SecureChannelError::DecryptFailed)
}

/// Encodes `ClientHelloSecure` (85 bytes).
pub fn encode_client_hello(
    client_eph_pub: &[u8; 32],
    client_id_pub: &[u8; 32],
    client_nonce: &[u8; 16],
) -> [u8; CLIENT_HELLO_LEN] {
    let mut buf = [0u8; CLIENT_HELLO_LEN];
    buf[..5].copy_from_slice(&MAGIC);
    buf[5..37].copy_from_slice(client_eph_pub);
    buf[37..69].copy_from_slice(client_id_pub);
    buf[69..85].copy_from_slice(client_nonce);
    buf
}

/// Encodes `ServerHelloSecure` (149 bytes).
pub fn encode_server_hello(
    server_eph_pub: &[u8; 32],
    server_id_pub: &[u8; 32],
    server_nonce: &[u8; 16],
    server_sig: &[u8; 64],
) -> [u8; SERVER_HELLO_LEN] {
    let mut buf = [0u8; SERVER_HELLO_LEN];
    buf[..5].copy_from_slice(&MAGIC);
    buf[5..37].copy_from_slice(server_eph_pub);
    buf[37..69].copy_from_slice(server_id_pub);
    buf[69..85].copy_from_slice(server_nonce);
    buf[85..149].copy_from_slice(server_sig);
    buf
}

fn random_bytes<const N: usize>() -> Result<Zeroizing<[u8; N]>, SecureChannelError> {
    let mut buf = Zeroizing::new([0u8; N]);
    getrandom::fill(&mut *buf).map_err(|e| SecureChannelError::RandomFailed(e.to_string()))?;
    Ok(buf)
}

/// Performs the client side of the `EAPP\x01` mutually authenticated handshake.
///
/// If `expected_server_public_key` is provided (from a pinned `SavedServer`), rejects any mismatch before sending
/// `ClientFinishSecure` so a MITM never receives a client signature or any application payload.
pub fn client_handshake<S: Read + Write>(
    stream: &mut S,
    identity: &DeviceIdentity,
    expected_server_public_key: Option<&[u8; 32]>,
) -> Result<HandshakeOutcome, SecureChannelError> {
    let client_eph_priv = random_bytes::<32>()?;
    let client_nonce = random_bytes::<16>()?;
    client_handshake_with_random(stream, identity, expected_server_public_key, &client_eph_priv, &client_nonce)
}

/// Deterministic variant of `client_handshake` for golden vector tests.
pub fn client_handshake_with_random<S: Read + Write>(
    stream: &mut S,
    identity: &DeviceIdentity,
    expected_server_public_key: Option<&[u8; 32]>,
    client_eph_priv: &[u8; 32],
    client_nonce: &[u8; 16],
) -> Result<HandshakeOutcome, SecureChannelError> {
    let client_eph_pub = x25519_public_from_private(client_eph_priv);
    let client_id_pub = identity.public_key_bytes();
    let hello = encode_client_hello(&client_eph_pub, &client_id_pub, client_nonce);
    stream.write_all(&hello)?;
    stream.flush()?;

    let mut server_hello = [0u8; SERVER_HELLO_LEN];
    stream.read_exact(&mut server_hello).map_err(|error| {
        if matches!(error.kind(), io::ErrorKind::UnexpectedEof | io::ErrorKind::ConnectionReset) {
            SecureChannelError::HandshakeClosedByPeer
        } else {
            SecureChannelError::Io(error)
        }
    })?;
    if server_hello[..5] != MAGIC {
        return Err(SecureChannelError::InvalidMagic);
    }
    let server_eph_pub: [u8; 32] = server_hello[5..37].try_into().unwrap();
    let server_id_pub: [u8; 32] = server_hello[37..69].try_into().unwrap();
    let server_nonce: [u8; 16] = server_hello[69..85].try_into().unwrap();
    let server_sig: [u8; 64] = server_hello[85..149].try_into().unwrap();

    if let Some(expected) = expected_server_public_key
        && expected != &server_id_pub
    {
        return Err(SecureChannelError::PinnedKeyMismatch {
            expected: encode_hex(expected),
            actual: encode_hex(&server_id_pub),
        });
    }

    let transcript_1 = compute_transcript_1(
        &client_eph_pub,
        &client_id_pub,
        client_nonce,
        &server_eph_pub,
        &server_id_pub,
        &server_nonce,
    );
    if !verify_signature(&server_id_pub, &transcript_1, &server_sig) {
        return Err(SecureChannelError::InvalidSignature);
    }

    let transcript_2 = compute_transcript_2(&transcript_1, &server_sig);
    let client_sig = identity.sign(&transcript_2);
    stream.write_all(&client_sig)?;
    stream.flush()?;

    let shared = compute_shared_secret(client_eph_priv, &server_eph_pub)?;
    let keys = derive_session_keys(&shared, &transcript_2);
    let peer_device_id = derive_device_id(&server_id_pub);
    let peer_fingerprint = format_fingerprint(&peer_device_id);
    Ok(HandshakeOutcome {
        peer_public_key: server_id_pub,
        peer_public_key_hex: encode_hex(&server_id_pub),
        peer_device_id,
        peer_fingerprint,
        transcript_1,
        transcript_2,
        send_key: keys.c2s_key,
        recv_key: keys.s2c_key,
    })
}

/// Performs the server side of the `EAPP\x01` mutually authenticated handshake.
///
/// If the caller already read the first 5 bytes to auto-detect `MAGIC`, pass them as `initial_5_bytes`.
pub fn server_handshake<S: Read + Write>(
    stream: &mut S,
    identity: &DeviceIdentity,
    initial_5_bytes: Option<[u8; 5]>,
) -> Result<HandshakeOutcome, SecureChannelError> {
    let server_eph_priv = random_bytes::<32>()?;
    let server_nonce = random_bytes::<16>()?;
    server_handshake_with_random(stream, identity, initial_5_bytes, &server_eph_priv, &server_nonce)
}

/// Deterministic variant of `server_handshake` for golden vector tests.
pub fn server_handshake_with_random<S: Read + Write>(
    stream: &mut S,
    identity: &DeviceIdentity,
    initial_5_bytes: Option<[u8; 5]>,
    server_eph_priv: &[u8; 32],
    server_nonce: &[u8; 16],
) -> Result<HandshakeOutcome, SecureChannelError> {
    let mut client_hello = [0u8; CLIENT_HELLO_LEN];
    if let Some(prefix) = initial_5_bytes {
        client_hello[..5].copy_from_slice(&prefix);
        stream.read_exact(&mut client_hello[5..])?;
    } else {
        stream.read_exact(&mut client_hello)?;
    }
    if client_hello[..5] != MAGIC {
        return Err(SecureChannelError::InvalidMagic);
    }
    let client_eph_pub: [u8; 32] = client_hello[5..37].try_into().unwrap();
    let client_id_pub: [u8; 32] = client_hello[37..69].try_into().unwrap();
    let client_nonce: [u8; 16] = client_hello[69..85].try_into().unwrap();

    let server_eph_pub = x25519_public_from_private(server_eph_priv);
    let server_id_pub = identity.public_key_bytes();
    let transcript_1 = compute_transcript_1(
        &client_eph_pub,
        &client_id_pub,
        &client_nonce,
        &server_eph_pub,
        &server_id_pub,
        server_nonce,
    );
    let server_sig = identity.sign(&transcript_1);
    let server_hello = encode_server_hello(&server_eph_pub, &server_id_pub, server_nonce, &server_sig);
    stream.write_all(&server_hello)?;
    stream.flush()?;

    let mut client_sig = [0u8; CLIENT_FINISH_LEN];
    stream.read_exact(&mut client_sig)?;
    let transcript_2 = compute_transcript_2(&transcript_1, &server_sig);
    if !verify_signature(&client_id_pub, &transcript_2, &client_sig) {
        return Err(SecureChannelError::InvalidSignature);
    }

    let shared = compute_shared_secret(server_eph_priv, &client_eph_pub)?;
    let keys = derive_session_keys(&shared, &transcript_2);
    let peer_device_id = derive_device_id(&client_id_pub);
    let peer_fingerprint = format_fingerprint(&peer_device_id);
    Ok(HandshakeOutcome {
        peer_public_key: client_id_pub,
        peer_public_key_hex: encode_hex(&client_id_pub),
        peer_device_id,
        peer_fingerprint,
        transcript_1,
        transcript_2,
        send_key: keys.s2c_key,
        recv_key: keys.c2s_key,
    })
}

/// Half of an encrypted full-duplex channel for reading authenticated records sequentially.
pub struct EncryptedReader<R> {
    inner: R,
    key: Zeroizing<[u8; 32]>,
    counter: u64,
    exhausted: bool,
}

impl<R> EncryptedReader<R> {
    pub fn new(inner: R, key: Zeroizing<[u8; 32]>) -> Self {
        Self { inner, key, counter: 0, exhausted: false }
    }

    pub fn get_ref(&self) -> &R {
        &self.inner
    }

    pub fn get_mut(&mut self) -> &mut R {
        &mut self.inner
    }
}

impl<R: Read> EncryptedReader<R> {
    /// Reads and decrypts the next encrypted record.
    pub fn read_record(&mut self) -> Result<Vec<u8>, SecureChannelError> {
        if self.exhausted {
            return Err(SecureChannelError::CounterOverflow);
        }
        let mut len_buf = [0u8; 4];
        self.inner.read_exact(&mut len_buf)?;
        let len = u32::from_be_bytes(len_buf) as usize;
        if len < TAG_LEN {
            return Err(SecureChannelError::RecordTooShort { len });
        }
        if len > MAX_CIPHERTEXT_LEN {
            return Err(SecureChannelError::RecordTooLarge { len });
        }
        let mut body = vec![0u8; len];
        self.inner.read_exact(&mut body)?;
        let plaintext = open_record(&self.key, self.counter, &body)?;
        match self.counter.checked_add(1) {
            Some(next) => self.counter = next,
            None => self.exhausted = true,
        }
        Ok(plaintext)
    }

    /// Reads and decrypts the next encrypted record while polling `closing` on `WouldBlock`/`TimedOut`
    /// (needed on Windows where `shutdown` does not reliably wake a blocked read).
    pub fn read_record_polling(&mut self, closing: &AtomicBool) -> Result<Option<Vec<u8>>, SecureChannelError> {
        if self.exhausted {
            return Err(SecureChannelError::CounterOverflow);
        }
        let mut len_buf = [0u8; 4];
        if !read_exact_polling(&mut self.inner, &mut len_buf, true, closing)? {
            return Ok(None);
        }
        let len = u32::from_be_bytes(len_buf) as usize;
        if len < TAG_LEN {
            return Err(SecureChannelError::RecordTooShort { len });
        }
        if len > MAX_CIPHERTEXT_LEN {
            return Err(SecureChannelError::RecordTooLarge { len });
        }
        let mut body = vec![0u8; len];
        if !read_exact_polling(&mut self.inner, &mut body, false, closing)? {
            return Err(SecureChannelError::Io(io::ErrorKind::UnexpectedEof.into()));
        }
        let plaintext = open_record(&self.key, self.counter, &body)?;
        match self.counter.checked_add(1) {
            Some(next) => self.counter = next,
            None => self.exhausted = true,
        }
        Ok(Some(plaintext))
    }
}

fn read_exact_polling<R: Read>(
    stream: &mut R,
    buffer: &mut [u8],
    at_start: bool,
    closing: &AtomicBool,
) -> Result<bool, SecureChannelError> {
    let mut filled = 0;
    while filled < buffer.len() {
        match stream.read(&mut buffer[filled..]) {
            Ok(0) if filled == 0 && at_start => return Ok(false),
            Ok(0) => return Err(SecureChannelError::Io(io::ErrorKind::UnexpectedEof.into())),
            Ok(count) => filled += count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) if matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {
                if closing.load(Ordering::Relaxed) {
                    return Ok(false);
                }
            }
            Err(error) => return Err(SecureChannelError::Io(error)),
        }
    }
    Ok(true)
}

/// Half of an encrypted full-duplex channel for writing authenticated records sequentially.
pub struct EncryptedWriter<W> {
    inner: W,
    key: Zeroizing<[u8; 32]>,
    counter: u64,
    exhausted: bool,
}

impl<W> EncryptedWriter<W> {
    pub fn new(inner: W, key: Zeroizing<[u8; 32]>) -> Self {
        Self { inner, key, counter: 0, exhausted: false }
    }

    pub fn get_ref(&self) -> &W {
        &self.inner
    }

    pub fn get_mut(&mut self) -> &mut W {
        &mut self.inner
    }
}

impl<W: Write> EncryptedWriter<W> {
    /// Encrypts and writes `plaintext` as a single framed ChaCha20-Poly1305 record.
    pub fn write_record(&mut self, plaintext: &[u8]) -> Result<(), SecureChannelError> {
        if self.exhausted {
            return Err(SecureChannelError::CounterOverflow);
        }
        let framed = seal_record(&self.key, self.counter, plaintext)?;
        self.inner.write_all(&framed)?;
        match self.counter.checked_add(1) {
            Some(next) => self.counter = next,
            None => self.exhausted = true,
        }
        Ok(())
    }
}

/// Split reader enum supporting both legacy plaintext and `EAPP\x01` encrypted streams.
pub enum TransportReader<R> {
    Plain(R),
    Encrypted(EncryptedReader<R>),
}

impl<R> TransportReader<R> {
    pub fn is_encrypted(&self) -> bool {
        matches!(self, Self::Encrypted(_))
    }

    pub fn get_ref(&self) -> &R {
        match self {
            Self::Plain(r) => r,
            Self::Encrypted(r) => r.get_ref(),
        }
    }
}

/// Split writer enum supporting both legacy plaintext and `EAPP\x01` encrypted streams.
pub enum TransportWriter<W> {
    Plain(W),
    Encrypted(EncryptedWriter<W>),
}

impl<W> TransportWriter<W> {
    pub fn is_encrypted(&self) -> bool {
        matches!(self, Self::Encrypted(_))
    }

    pub fn get_ref(&self) -> &W {
        match self {
            Self::Plain(w) => w,
            Self::Encrypted(w) => w.get_ref(),
        }
    }
}

impl<W: Write> TransportWriter<W> {
    /// Writes a pre-encoded DeskMelt wire frame (`5-byte header || payload`).
    pub fn write_frame(&mut self, frame: &[u8]) -> Result<(), SecureChannelError> {
        match self {
            Self::Plain(writer) => {
                writer.write_all(frame)?;
                Ok(())
            }
            Self::Encrypted(writer) => writer.write_record(frame),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::{Arc, Condvar, Mutex};
    use std::thread;

    #[derive(Default)]
    struct HalfPipe {
        buf: Mutex<(VecDeque<u8>, bool)>,
        ready: Condvar,
    }

    struct DuplexStream {
        rx: Arc<HalfPipe>,
        tx: Arc<HalfPipe>,
    }

    impl DuplexStream {
        fn pair() -> (Self, Self) {
            let a = Arc::new(HalfPipe::default());
            let b = Arc::new(HalfPipe::default());
            (Self { rx: a.clone(), tx: b.clone() }, Self { rx: b, tx: a })
        }

        fn clone_half(&self) -> Self {
            Self { rx: self.rx.clone(), tx: self.tx.clone() }
        }
    }

    impl Drop for DuplexStream {
        fn drop(&mut self) {
            let mut guard = self.tx.buf.lock().unwrap();
            guard.1 = true;
            self.tx.ready.notify_all();
        }
    }

    impl Read for DuplexStream {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            let mut guard = self.rx.buf.lock().unwrap();
            while guard.0.is_empty() && !guard.1 {
                guard = self.rx.ready.wait(guard).unwrap();
            }
            let n = out.len().min(guard.0.len());
            for byte in &mut out[..n] {
                *byte = guard.0.pop_front().unwrap();
            }
            Ok(n)
        }
    }

    impl Write for DuplexStream {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            let mut guard = self.tx.buf.lock().unwrap();
            guard.0.extend(data);
            self.tx.ready.notify_all();
            Ok(data.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn handshake_and_bidirectional_encrypted_records_round_trip() {
        let server_id = DeviceIdentity::generate().unwrap();
        let client_id = DeviceIdentity::generate().unwrap();
        let expected_server_pub = server_id.public_key_bytes();
        let expected_client_device_id = client_id.device_id();

        let (mut client_stream, mut server_stream) = DuplexStream::pair();

        let server_thread = thread::spawn(move || {
            let mut prefix = [0u8; 5];
            server_stream.read_exact(&mut prefix).unwrap();
            assert_eq!(prefix, MAGIC);
            let outcome = server_handshake(&mut server_stream, &server_id, Some(prefix)).unwrap();
            assert_eq!(outcome.peer_device_id, expected_client_device_id);

            let mut reader = EncryptedReader::new(server_stream.clone_half(), outcome.recv_key);
            let mut writer = EncryptedWriter::new(server_stream, outcome.send_key);
            let msg1 = reader.read_record().unwrap();
            assert_eq!(msg1, b"hello from client");
            writer.write_record(b"hello from server").unwrap();
        });

        let outcome = client_handshake(&mut client_stream, &client_id, Some(&expected_server_pub)).unwrap();
        let mut reader = EncryptedReader::new(client_stream.clone_half(), outcome.recv_key);
        let mut writer = EncryptedWriter::new(client_stream, outcome.send_key);
        writer.write_record(b"hello from client").unwrap();
        let reply = reader.read_record().unwrap();
        assert_eq!(reply, b"hello from server");
        drop(writer);
        drop(reader);
        server_thread.join().unwrap();
    }

    #[test]
    fn client_rejects_mismatched_pinned_server_key() {
        let server_id = DeviceIdentity::generate().unwrap();
        let wrong_server = DeviceIdentity::generate().unwrap();
        let client_id = DeviceIdentity::generate().unwrap();
        let wrong_pub = wrong_server.public_key_bytes();

        let (mut client_stream, mut server_stream) = DuplexStream::pair();
        let server_thread = thread::spawn(move || {
            let _ = server_handshake(&mut server_stream, &server_id, None);
        });

        let err = client_handshake(&mut client_stream, &client_id, Some(&wrong_pub)).unwrap_err();
        assert!(matches!(err, SecureChannelError::PinnedKeyMismatch { .. }));
        drop(client_stream);
        server_thread.join().unwrap();
    }

    #[test]
    fn tampered_ciphertext_and_reordered_counter_fail_authentication() {
        let key = [0x42u8; 32];
        let framed = seal_record(&key, 0, b"secret payload").unwrap();
        let body = &framed[4..];
        assert_eq!(open_record(&key, 0, body).unwrap(), b"secret payload");

        // Wrong counter fails AAD/nonce verification.
        assert!(matches!(open_record(&key, 1, body), Err(SecureChannelError::DecryptFailed)));

        // Bit flip fails Poly1305 tag verification.
        let mut tampered = body.to_vec();
        tampered[0] ^= 0x01;
        assert!(matches!(open_record(&key, 0, &tampered), Err(SecureChannelError::DecryptFailed)));

        // All-zero X25519 peer public key produces all-zero shared secret and is rejected.
        assert!(matches!(
            compute_shared_secret(&[0x11u8; 32], &[0u8; 32]),
            Err(SecureChannelError::WeakSharedSecret)
        ));
    }

    #[test]
    fn client_reports_clear_error_when_server_closes_during_handshake() {
        let client_id = DeviceIdentity::generate().unwrap();
        let (mut client_stream, server_stream) = DuplexStream::pair();
        // Simulate server closing TCP connection immediately on accept (e.g. NetworkPolicy refusal).
        drop(server_stream);

        let err = client_handshake(&mut client_stream, &client_id, None).unwrap_err();
        assert!(matches!(err, SecureChannelError::HandshakeClosedByPeer));
        assert!(err.to_string().contains("Network Access Mode / Allowed Subnets"));
    }
}
