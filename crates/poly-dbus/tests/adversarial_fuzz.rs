//! Deterministic PRNG-driven adversarial fuzz & robustness suite for `poly-dbus`.
//!
//! Exercises wire signature validation, marshalling/unmarshalling, `Reader::align`
//! & `Writer::pad` edge cases, `Message::length`/`Message::decode`, `Stream`
//! incremental framing, SASL `ServerAuth`, `MatchRule::parse`, and `Bus::receive`.

use poly_dbus::{
    auth::ServerAuth,
    bus::{Bus, MatchRule},
    message::{Message, Stream},
    wire::{Reader, Writer, complete_type, unmarshal, valid_signature},
};

struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed.max(1))
    }

    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn usize(&mut self, bound: usize) -> usize {
        if bound == 0 { 0 } else { (self.next() as usize) % bound }
    }
}

#[test]
fn adversarial_wire_and_message_edge_cases() {
    // 1. Malformed dict-entry signatures (previously panicked via slice out-of-bounds).
    for sig in ["{", "{}", "{s", "a{", "a{s", "a{}", "a{sv", "(", "()", "a(s"] {
        assert!(!valid_signature(sig));
        let _ = complete_type(sig.as_bytes());
        let _ = unmarshal(&[0u8; 64], sig, false);
        let mut r = Reader::new(&[0u8; 64], false);
        let _ = r.value(sig);
    }

    // 2. Reader::at with usize::MAX must never overflow in align().
    let mut r = Reader::at(&[1, 2, 3, 4], usize::MAX, false);
    assert!(r.u32().is_err());
    assert!(r.value("t").is_err());

    // 3. Writer::pad(0) must never divide by zero.
    let mut w = Writer::new();
    w.pad(0);
    w.pad(1);
    assert!(w.buf.is_empty());

    // 4. Message::length with u32::MAX body_len & fields_len must not wrap on 32-bit or overflow.
    let mut hdr = [0u8; 16];
    hdr[0] = b'l';
    hdr[1] = 1; // MethodCall
    hdr[3] = 1; // protocol version 1
    hdr[4..8].copy_from_slice(&u32::MAX.to_le_bytes()); // body_len
    hdr[8..12].copy_from_slice(&1u32.to_le_bytes()); // serial
    hdr[12..16].copy_from_slice(&u32::MAX.to_le_bytes()); // fields_len
    assert!(matches!(Message::length(&hdr), Some(Err(_))));

    // 5. Stream handles hundreds of small messages without quadratic slowdown.
    let mut stream = Stream::default();
    let msg = Message::method_call(
        Some("org.freedesktop.DBus"),
        "/org/freedesktop/DBus",
        Some("org.freedesktop.DBus"),
        "Hello",
        Vec::new(),
    );
    let encoded = msg.encode(1);
    let mut batch = Vec::with_capacity(encoded.len() * 500);
    for _ in 0..500 {
        batch.extend_from_slice(&encoded);
    }
    stream.push(&batch);
    let mut count = 0usize;
    while let Some(res) = stream.next_message() {
        assert!(res.is_ok());
        count += 1;
    }
    assert_eq!(count, 500);
    assert!(stream.is_empty());
}

#[test]
fn deterministic_prng_dbus_fuzz() {
    let mut rng = Rng::new(0x4442_5553_5f46_555a);

    let seed_msg = Message::method_call(
        Some("org.freedesktop.DBus"),
        "/org/freedesktop/DBus",
        Some("org.freedesktop.DBus"),
        "Hello",
        Vec::new(),
    )
    .encode(1);

    // Prefix truncations of a valid message.
    for len in 0..=seed_msg.len() {
        let _ = Message::length(&seed_msg[..len]);
        let _ = Message::decode(&seed_msg[..len]);
    }

    // 300 mutated valid messages + 300 random blobs.
    for i in 0..600 {
        let mut buf = if i < 300 {
            let mut b = seed_msg.clone();
            if i % 4 == 0 {
                b.resize(rng.usize(seed_msg.len() + 64), 0);
            }
            for _ in 0..(1 + rng.usize(10)) {
                if b.is_empty() {
                    break;
                }
                let p = rng.usize(b.len());
                b[p] = (rng.next() & 0xff) as u8;
            }
            b
        } else {
            let mut b = vec![0u8; rng.usize(256)];
            for byte in &mut b {
                *byte = (rng.next() & 0xff) as u8;
            }
            b
        };

        let _ = Message::length(&buf);
        let _ = Message::decode(&buf);
        let mut s = Stream::default();
        s.push(&buf);
        let _ = s.next_message();

        // Auth + Bus receive fuzzing.
        let mut auth = ServerAuth::new("0123456789abcdef0123456789abcdef", Some(1000));
        let _ = auth.receive(&buf);
        let _ = auth.take_output();

        let mut bus = Bus::new("0123456789abcdef0123456789abcdef");
        let cid = bus.connect(Some(1000));
        bus.receive(cid, &buf);
        let _ = bus.take_output(cid);

        // Signature and match rule fuzzing from ASCII projection.
        if !buf.is_empty() {
            let sig_chars = b"ybnqiuxtdsogav(){},='";
            for b in &mut buf {
                *b = sig_chars[(*b as usize) % sig_chars.len()];
            }
            let s = core::str::from_utf8(&buf).unwrap();
            let _ = valid_signature(s);
            let _ = complete_type(s.as_bytes());
            let _ = unmarshal(&seed_msg, s, i % 2 == 0);
            let _ = MatchRule::parse(s);
        }
    }
}
