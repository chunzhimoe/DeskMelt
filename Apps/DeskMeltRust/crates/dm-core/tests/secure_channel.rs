//! Golden cross-language cryptographic vectors (`Packages/DeskMeltKit/Tests/Fixtures/transport/secure-channel.json`),
//! proving bit-for-bit interoperability between Apple `CryptoKit` and Rust `dm-core` for `P-device-identity` and
//! `P-secure-channel`.

use dm_core::device_identity::{
    DeviceIdentity, decode_hex, decode_hex_array, derive_device_id, encode_hex, format_fingerprint, verify_signature,
};
use dm_core::secure_channel::{
    SERVER_HELLO_LEN, compute_shared_secret, compute_transcript_1, compute_transcript_2, derive_session_keys,
    encode_client_hello, encode_server_hello, open_record, seal_record, x25519_public_from_private,
};
use serde_json::Value;

fn fixture() -> Value {
    serde_json::from_str(include_str!(
        "../../../../../Packages/DeskMeltKit/Tests/Fixtures/transport/secure-channel.json"
    ))
    .unwrap()
}

#[test]
fn golden_identities() {
    for item in fixture()["identities"].as_array().unwrap() {
        let name = item["name"].as_str().unwrap();
        let seed_hex = item["seedHex"].as_str().unwrap();
        let id = DeviceIdentity::from_seed_hex(seed_hex).unwrap();
        assert_eq!(id.public_key_hex(), item["publicKeyHex"].as_str().unwrap(), "{name}: publicKeyHex");
        assert_eq!(derive_device_id(&id.public_key_bytes()), item["deviceId"].as_str().unwrap(), "{name}: deviceId");
        assert_eq!(format_fingerprint(&id.device_id()), item["fingerprint"].as_str().unwrap(), "{name}: fingerprint");
    }
}

#[test]
fn golden_handshake_and_records() {
    let root = fixture();
    let hs = &root["handshake"];

    let client_id = DeviceIdentity::from_seed_hex(hs["clientIdentitySeedHex"].as_str().unwrap()).unwrap();
    let server_id = DeviceIdentity::from_seed_hex(hs["serverIdentitySeedHex"].as_str().unwrap()).unwrap();
    assert_eq!(client_id.device_id(), hs["clientDeviceId"].as_str().unwrap());
    assert_eq!(server_id.device_id(), hs["serverDeviceId"].as_str().unwrap());

    let client_eph_seed: [u8; 32] = decode_hex_array(hs["clientEphemeralSeedHex"].as_str().unwrap()).unwrap();
    let server_eph_seed: [u8; 32] = decode_hex_array(hs["serverEphemeralSeedHex"].as_str().unwrap()).unwrap();
    let client_nonce: [u8; 16] = decode_hex_array(hs["clientNonceHex"].as_str().unwrap()).unwrap();
    let server_nonce: [u8; 16] = decode_hex_array(hs["serverNonceHex"].as_str().unwrap()).unwrap();

    let client_eph_pub = x25519_public_from_private(&client_eph_seed);
    let server_eph_pub = x25519_public_from_private(&server_eph_seed);
    assert_eq!(encode_hex(&client_eph_pub), hs["clientEphemeralPublicHex"].as_str().unwrap());
    assert_eq!(encode_hex(&server_eph_pub), hs["serverEphemeralPublicHex"].as_str().unwrap());

    let client_hello = encode_client_hello(&client_eph_pub, &client_id.public_key_bytes(), &client_nonce);
    assert_eq!(encode_hex(&client_hello), hs["clientHelloHex"].as_str().unwrap());

    let transcript_1 = compute_transcript_1(
        &client_eph_pub,
        &client_id.public_key_bytes(),
        &client_nonce,
        &server_eph_pub,
        &server_id.public_key_bytes(),
        &server_nonce,
    );
    assert_eq!(encode_hex(&transcript_1), hs["transcript1Hex"].as_str().unwrap());

    // Verify Swift CryptoKit's Ed25519 ServerHello signature (Apple CoreCrypto uses hedged Ed25519, so we verify
    // the fixture's signature bytes directly AND verify our own Rust signature verifies under the same public key).
    let expected_server_hello: [u8; SERVER_HELLO_LEN] =
        decode_hex_array(hs["serverHelloHex"].as_str().unwrap()).unwrap();
    let swift_server_sig: [u8; 64] = expected_server_hello[85..149].try_into().unwrap();
    assert!(
        verify_signature(&server_id.public_key_bytes(), &transcript_1, &swift_server_sig),
        "Rust must verify Swift CryptoKit's ServerHello Ed25519 signature"
    );
    assert_eq!(
        encode_server_hello(&server_eph_pub, &server_id.public_key_bytes(), &server_nonce, &swift_server_sig),
        expected_server_hello
    );
    let rust_server_sig = server_id.sign(&transcript_1);
    assert!(verify_signature(&server_id.public_key_bytes(), &transcript_1, &rust_server_sig));

    let transcript_2 = compute_transcript_2(&transcript_1, &swift_server_sig);
    assert_eq!(encode_hex(&transcript_2), hs["transcript2Hex"].as_str().unwrap());

    let swift_client_finish: [u8; 64] = decode_hex_array(hs["clientFinishHex"].as_str().unwrap()).unwrap();
    assert!(
        verify_signature(&client_id.public_key_bytes(), &transcript_2, &swift_client_finish),
        "Rust must verify Swift CryptoKit's ClientFinish Ed25519 signature"
    );
    let rust_client_finish = client_id.sign(&transcript_2);
    assert!(verify_signature(&client_id.public_key_bytes(), &transcript_2, &rust_client_finish));

    let shared_c = compute_shared_secret(&client_eph_seed, &server_eph_pub).unwrap();
    let shared_s = compute_shared_secret(&server_eph_seed, &client_eph_pub).unwrap();
    assert_eq!(*shared_c, *shared_s);
    assert_eq!(encode_hex(&*shared_c), hs["sharedSecretHex"].as_str().unwrap());

    let keys = derive_session_keys(&shared_c, &transcript_2);
    assert_eq!(encode_hex(&*keys.c2s_key), hs["c2sKeyHex"].as_str().unwrap());
    assert_eq!(encode_hex(&*keys.s2c_key), hs["s2cKeyHex"].as_str().unwrap());

    for rec in root["records"].as_array().unwrap() {
        let name = rec["name"].as_str().unwrap();
        let direction = rec["direction"].as_str().unwrap();
        let counter = rec["counter"].as_u64().unwrap();
        let plaintext = decode_hex(rec["plaintextHex"].as_str().unwrap()).unwrap();
        let expected_record = decode_hex(rec["recordHex"].as_str().unwrap()).unwrap();
        let key = match direction {
            "c2s" => &*keys.c2s_key,
            "s2c" => &*keys.s2c_key,
            other => panic!("unexpected direction {other}"),
        };
        let sealed = seal_record(key, counter, &plaintext).unwrap();
        assert_eq!(sealed, expected_record, "{name}: sealed bytes must match Swift CryptoKit bit-for-bit");
        let opened = open_record(key, counter, &expected_record[4..]).unwrap();
        assert_eq!(opened, plaintext, "{name}: opened plaintext");
    }
}
