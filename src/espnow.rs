//! Receives encrypted messages over ESP-NOW while the hotspot runs.
//!
//! A message is either the JSON body of `POST /api/state`, `{"get":"button"}`, which the
//! shield answers with a broadcast of its button actions:
//! `{"to":"<requester MAC, 12 hex digits>","reply_to":<counter of the request>,"single":"next",
//! ...,"hold6":"none"}`, or `{"get":"state"}`, answered with the settings as saved to flash
//! (`Settings::encode`) in hex: `{"to":"...","reply_to":...,"state":"5041573480..."}`. Frames are sealed as described in `espnow_frame.rs`; replies use a
//! random counter, as the shield cannot keep one across restarts, and `to` and `reply_to` tell
//! the requester that the reply is fresh and meant for it.

use core::fmt::{self, Write as _};
use core::sync::atomic::Ordering;

use esp_hal::efuse::{self, InterfaceMacAddress};
use esp_hal::rng::Rng;
use esp_radio::esp_now::{BROADCAST_ADDRESS, EspNow, EspNowWifiInterface, PeerInfo};
use serde::Deserialize;

use crate::espnow_frame::{self, Cipher, MAX_COUNTER, MAX_FRAME, MAX_MESSAGE, ReplayGuard};
use crate::http;
use crate::state::{self, AP_ACTIVE, GESTURE_NAMES};

const KEY: Option<[u8; 32]> = espnow_frame::parse_key(env!("ESPNOW_KEY"));
/// Senders whose last counter is remembered.
const SENDERS: usize = 8;

pub fn enabled() -> bool {
    KEY.is_some()
}

#[derive(Deserialize)]
struct Request<'a> {
    get: Option<&'a str>,
}

pub async fn run(mut esp_now: EspNow) -> ! {
    let Some(key) = KEY else {
        core::future::pending().await
    };
    // ESP-NOW only runs with the access point, so broadcast through its interface.
    let broadcast = PeerInfo {
        interface: EspNowWifiInterface::AccessPoint,
        peer_address: BROADCAST_ADDRESS,
        lmk: None,
        channel: None,
        encrypt: false,
    };
    if let Err(e) = esp_now.modify_peer(broadcast) {
        log::warn!("ESP-NOW: cannot set up replies: {e:?}");
    }
    log::info!(
        "ESP-NOW: listening on channel {} while the hotspot runs",
        espnow_frame::CHANNEL
    );
    let cipher = espnow_frame::cipher(&key);
    let mut replay = ReplayGuard::<SENDERS>::new();
    let mut plain = [0u8; MAX_FRAME];
    loop {
        let received = esp_now.receive_async().await;
        let src = received.info.src_address;
        if !AP_ACTIVE.load(Ordering::Relaxed) {
            log::info!(
                "ESP-NOW: ignored a frame from {}: hotspot is off",
                Mac(&src)
            );
            continue;
        }
        let Some((counter, message)) =
            espnow_frame::open(&cipher, &src, received.data(), &mut plain)
        else {
            log::info!(
                "ESP-NOW: ignored {} bytes from {}: not sealed with ESPNOW_KEY",
                received.data().len(),
                Mac(&src)
            );
            continue;
        };
        if !replay.accept(src, counter) {
            log::warn!("ESP-NOW: replayed frame {counter} from {}", Mac(&src));
            continue;
        }
        let get = serde_json_core::from_slice::<Request>(message)
            .ok()
            .and_then(|(r, _)| r.get);
        match get {
            Some("button") => {
                log::info!("ESP-NOW: {} asked for the button actions", Mac(&src));
                let actions = state::settings().button.actions;
                reply(&mut esp_now, &cipher, &src, counter, |json| {
                    for (name, action) in GESTURE_NAMES.iter().zip(actions) {
                        let _ = write!(json, ",\"{name}\":\"{}\"", action.name());
                    }
                })
                .await;
            }
            Some("state") => {
                log::info!("ESP-NOW: {} asked for the state", Mac(&src));
                let encoded = state::settings().encode();
                reply(&mut esp_now, &cipher, &src, counter, |json| {
                    let _ = write!(json, ",\"state\":\"");
                    for b in encoded {
                        let _ = write!(json, "{b:02x}");
                    }
                    let _ = json.push('"');
                })
                .await;
            }
            Some(_) => log::warn!("ESP-NOW: unknown request from {}", Mac(&src)),
            None => match http::apply_patch(message) {
                Ok(()) => log::info!("ESP-NOW: applied frame {counter} from {}", Mac(&src)),
                Err(e) => log::warn!("ESP-NOW: frame {counter} from {}: {e}", Mac(&src)),
            },
        }
    }
}

/// Broadcasts a reply to `request`; `fields` adds the fields after `to` and `reply_to`.
async fn reply(
    esp_now: &mut EspNow,
    cipher: &Cipher,
    to: &[u8; 6],
    request: u64,
    fields: impl FnOnce(&mut heapless::String<MAX_MESSAGE>),
) {
    let mut json = heapless::String::<MAX_MESSAGE>::new();
    let _ = write!(json, "{{\"to\":\"");
    for b in to {
        let _ = write!(json, "{b:02x}");
    }
    let _ = write!(json, "\",\"reply_to\":{request}");
    fields(&mut json);
    if json.push('}').is_err() {
        log::error!("ESP-NOW: the reply does not fit in a frame");
        return;
    }
    let rng = Rng::new();
    let counter = ((rng.random() as u64) << 32 | rng.random() as u64) & MAX_COUNTER;
    // Not `Interface::access_point()`: that takes the interface, which the network stack owns.
    let mac: [u8; 6] = efuse::interface_mac_address(InterfaceMacAddress::AccessPoint)
        .as_bytes()
        .try_into()
        .unwrap();
    let mut frame = [0u8; MAX_FRAME];
    let Some(n) = espnow_frame::seal(cipher, &mac, counter, json.as_bytes(), &mut frame) else {
        return;
    };
    match esp_now.send_async(&BROADCAST_ADDRESS, &frame[..n]).await {
        Ok(()) => log::info!("ESP-NOW: replied to {}", Mac(to)),
        Err(e) => log::warn!("ESP-NOW: sending the reply failed: {e:?}"),
    }
}

struct Mac<'a>(&'a [u8; 6]);

impl fmt::Display for Mac<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [a, b, c, d, e, g] = self.0;
        write!(f, "{a:02x}:{b:02x}:{c:02x}:{d:02x}:{e:02x}:{g:02x}")
    }
}
