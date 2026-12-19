//! The encrypted ESP-NOW frame, shared by the shield and the sender example.
//!
//! A frame is `[version = 1][counter: 6 bytes, little-endian][ciphertext][tag: 16 bytes]`. The
//! plaintext is the JSON accepted by `POST /api/state`. It is encrypted with ChaCha20-Poly1305
//! and the 32-byte `ESPNOW_KEY`; the nonce is the sender's MAC address followed by the counter
//! bytes, so senders sharing the key never reuse a nonce. The version and counter are
//! authenticated as associated data. Each sender must increase its counter with every frame,
//! also across restarts; the receiver rejects counters it has already seen from that sender.

use chacha20poly1305::aead::inout::InOutBuf;
use chacha20poly1305::{AeadInOut, ChaCha20Poly1305, KeyInit, Nonce, Tag};

pub use chacha20poly1305::ChaCha20Poly1305 as Cipher;

const VERSION: u8 = 1;
/// The Wi-Fi channel of the shield's access point, where it listens for ESP-NOW.
pub const CHANNEL: u8 = 1;
const HEADER_LEN: usize = 7;
const TAG_LEN: usize = 16;
/// The ESP-NOW v1 payload limit.
pub const MAX_FRAME: usize = 250;
pub const MAX_MESSAGE: usize = MAX_FRAME - HEADER_LEN - TAG_LEN;
pub const MAX_COUNTER: u64 = (1 << 48) - 1;

/// Parses a key of 64 hex digits; an empty string means no key.
pub const fn parse_key(hex: &str) -> Option<[u8; 32]> {
    const fn digit(c: u8) -> u8 {
        match c {
            b'0'..=b'9' => c - b'0',
            b'a'..=b'f' => c - b'a' + 10,
            b'A'..=b'F' => c - b'A' + 10,
            _ => panic!("ESPNOW_KEY must be 64 hex digits"),
        }
    }
    let hex = hex.as_bytes();
    if hex.is_empty() {
        return None;
    }
    assert!(hex.len() == 64, "ESPNOW_KEY must be 64 hex digits");
    let mut key = [0u8; 32];
    let mut i = 0;
    while i < 32 {
        key[i] = digit(hex[2 * i]) << 4 | digit(hex[2 * i + 1]);
        i += 1;
    }
    Some(key)
}

pub fn cipher(key: &[u8; 32]) -> Cipher {
    ChaCha20Poly1305::new(key.into())
}

fn nonce(mac: &[u8; 6], counter: &[u8]) -> Nonce {
    let mut nonce = [0u8; 12];
    nonce[..6].copy_from_slice(mac);
    nonce[6..].copy_from_slice(counter);
    nonce.into()
}

/// Encrypts `message` from the sender `mac` into `out`; returns the frame length.
pub fn seal(
    cipher: &Cipher,
    mac: &[u8; 6],
    counter: u64,
    message: &[u8],
    out: &mut [u8; MAX_FRAME],
) -> Option<usize> {
    if message.len() > MAX_MESSAGE || counter > MAX_COUNTER {
        return None;
    }
    let end = HEADER_LEN + message.len();
    let (header, rest) = out.split_at_mut(HEADER_LEN);
    header[0] = VERSION;
    header[1..].copy_from_slice(&counter.to_le_bytes()[..6]);
    let body = &mut rest[..message.len()];
    body.copy_from_slice(message);
    let tag = cipher
        .encrypt_inout_detached(&nonce(mac, &header[1..]), header, InOutBuf::from(body))
        .ok()?;
    out[end..end + TAG_LEN].copy_from_slice(&tag);
    Some(end + TAG_LEN)
}

/// Decrypts a frame from the sender `mac` into `buf`; returns the counter and the message.
/// Returns `None` for anything that is not an authentic frame.
pub fn open<'a>(
    cipher: &Cipher,
    mac: &[u8; 6],
    frame: &[u8],
    buf: &'a mut [u8; MAX_FRAME],
) -> Option<(u64, &'a [u8])> {
    if frame.len() < HEADER_LEN + TAG_LEN || frame.len() > MAX_FRAME || frame[0] != VERSION {
        return None;
    }
    let (header, rest) = frame.split_at(HEADER_LEN);
    let (body, tag) = rest.split_at(rest.len() - TAG_LEN);
    let tag = Tag::try_from(tag).ok()?;
    let plain = &mut buf[..body.len()];
    plain.copy_from_slice(body);
    cipher
        .decrypt_inout_detached(
            &nonce(mac, &header[1..]),
            header,
            InOutBuf::from(&mut *plain),
            &tag,
        )
        .ok()?;
    let mut counter = [0u8; 8];
    counter[..6].copy_from_slice(&header[1..]);
    Some((u64::from_le_bytes(counter), plain))
}

/// The highest counter seen from the last `N` senders, most recent first.
pub struct ReplayGuard<const N: usize> {
    senders: [Option<([u8; 6], u64)>; N],
}

impl<const N: usize> ReplayGuard<N> {
    pub const fn new() -> Self {
        Self { senders: [None; N] }
    }

    /// Records the counter of an authentic frame; false if it is not newer than the last one
    /// from that sender. Only authentic frames may be recorded, so others cannot push senders
    /// out of the list.
    pub fn accept(&mut self, mac: [u8; 6], counter: u64) -> bool {
        let found = self
            .senders
            .iter()
            .position(|s| matches!(s, Some((m, _)) if *m == mac));
        let index = match found {
            Some(i) => {
                if matches!(self.senders[i], Some((_, last)) if counter <= last) {
                    return false;
                }
                i
            }
            // Forget the least recently heard sender.
            None => N - 1,
        };
        self.senders[..=index].rotate_right(1);
        self.senders[0] = Some((mac, counter));
        true
    }
}
