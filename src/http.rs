//! A small HTTP/1.1 server: the control page and a JSON API.
//!
//! - `GET /` the control page
//! - `GET /api/state` the settings and status
//! - `POST /api/state` changes the settings; every field is optional

use core::fmt::Write as _;
use core::net::Ipv4Addr;
use core::sync::atomic::Ordering;

use embassy_net::{Stack, tcp::TcpSocket};
use embassy_time::{Duration, Instant};
use embedded_io_async::Write;
use serde::Deserialize;

use crate::button;
use crate::state::{
    self, AP_ACTIVE, Action, EST_MA, GESTURE_NAMES, GESTURES, MAX_POWER_LIMIT_MA, Pattern, RSSI,
    STA_CONNECTED, STA_IP, Settings, StripSettings, ZONE_NAMES, ZONES,
};

const INDEX_HTML: &str = include_str!("index.html");
const MAX_HEADER: usize = 1536;
const MAX_BODY: usize = 1024;

pub async fn serve(stack: Stack<'static>, hostname: &'static str) -> ! {
    let mut rx_buffer = [0u8; 1536];
    let mut tx_buffer = [0u8; 2048];
    let mut request = [0u8; MAX_HEADER + MAX_BODY];
    loop {
        let mut socket = TcpSocket::new(stack, &mut rx_buffer, &mut tx_buffer);
        socket.set_timeout(Some(Duration::from_secs(10)));
        if socket.accept(80).await.is_err() {
            continue;
        }
        if let Err(e) = handle(&mut socket, &mut request, hostname).await {
            log::debug!("HTTP connection error: {e:?}");
        }
        let _ = socket.flush().await;
        socket.close();
        // Let the close handshake finish before the socket is dropped (which aborts it).
        let _ = embassy_time::with_timeout(Duration::from_millis(500), socket.flush()).await;
        socket.abort();
    }
}

#[derive(Debug)]
enum Error {
    Tcp,
    Closed,
}

impl From<embassy_net::tcp::Error> for Error {
    fn from(_: embassy_net::tcp::Error) -> Self {
        Error::Tcp
    }
}

async fn handle(socket: &mut TcpSocket<'_>, buf: &mut [u8], hostname: &str) -> Result<(), Error> {
    // Read the header.
    let mut len = 0;
    let header_end = loop {
        if len >= MAX_HEADER {
            return respond(
                socket,
                "431 Request Header Fields Too Large",
                "text/plain",
                b"",
            )
            .await;
        }
        let n = socket.read(&mut buf[len..MAX_HEADER]).await?;
        if n == 0 {
            return Err(Error::Closed);
        }
        len += n;
        if let Some(pos) = find(&buf[..len], b"\r\n\r\n") {
            break pos + 4;
        }
    };

    let header = core::str::from_utf8(&buf[..header_end]).unwrap_or("");
    let mut lines = header.split("\r\n");
    let mut request_line = lines.next().unwrap_or("").split(' ');
    let method = request_line.next().unwrap_or("");
    let path = request_line.next().unwrap_or("/");
    let path = path.split('?').next().unwrap_or("/");
    let content_length = lines
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.trim().eq_ignore_ascii_case("content-length"))
        .and_then(|(_, value)| value.trim().parse::<usize>().ok())
        .unwrap_or(0);

    match (method, path) {
        ("GET", "/") | ("GET", "/index.html") => {
            respond(
                socket,
                "200 OK",
                "text/html; charset=utf-8",
                INDEX_HTML.as_bytes(),
            )
            .await
        }
        ("GET", "/api/state") => {
            let json = state_json(hostname);
            respond(socket, "200 OK", "application/json", json.as_bytes()).await
        }
        ("POST", "/api/state") => {
            if content_length == 0 || content_length > MAX_BODY {
                return respond(socket, "400 Bad Request", "text/plain", b"Bad body length").await;
            }
            // Read the rest of the body after the header.
            let body_end = header_end + content_length;
            while len < body_end {
                let n = socket.read(&mut buf[len..body_end]).await?;
                if n == 0 {
                    return Err(Error::Closed);
                }
                len += n;
            }
            match apply_patch(&buf[header_end..body_end]) {
                Ok(()) => {
                    let json = state_json(hostname);
                    respond(socket, "200 OK", "application/json", json.as_bytes()).await
                }
                Err(message) => {
                    respond(socket, "400 Bad Request", "text/plain", message.as_bytes()).await
                }
            }
        }
        ("GET", "/favicon.ico") => respond(socket, "204 No Content", "text/plain", b"").await,
        // Everything else, such as phones probing for a captive portal, goes to the page.
        ("GET", _) => {
            socket
                .write_all(
                    b"HTTP/1.1 302 Found\r\nLocation: /\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .await?;
            Ok(())
        }
        _ => respond(socket, "405 Method Not Allowed", "text/plain", b"").await,
    }
}

async fn respond(
    socket: &mut TcpSocket<'_>,
    status: &str,
    content_type: &str,
    body: &[u8],
) -> Result<(), Error> {
    let mut head = heapless::String::<192>::new();
    let _ = write!(
        head,
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    socket.write_all(head.as_bytes()).await?;
    socket.write_all(body).await?;
    Ok(())
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

#[derive(Deserialize)]
struct StripPatch<'a> {
    pattern: Option<&'a str>,
    brightness: Option<u32>,
    r: Option<u32>,
    g: Option<u32>,
    b: Option<u32>,
    speed: Option<u32>,
    density: Option<u32>,
}

#[derive(Deserialize)]
struct ButtonPatch<'a> {
    /// Pattern names; replaces the whole cycle list.
    #[serde(borrow)]
    cycle: Option<heapless::Vec<&'a str, 32>>,
    single: Option<&'a str>,
    double: Option<&'a str>,
    triple: Option<&'a str>,
    hold1: Option<&'a str>,
    hold3: Option<&'a str>,
    hold6: Option<&'a str>,
}

#[derive(Deserialize)]
struct Patch<'a> {
    on: Option<bool>,
    brightness: Option<u32>,
    power_limit_ma: Option<u32>,
    link: Option<bool>,
    #[serde(borrow)]
    left: Option<StripPatch<'a>>,
    #[serde(borrow)]
    right: Option<StripPatch<'a>>,
    #[serde(borrow)]
    top: Option<StripPatch<'a>>,
    #[serde(borrow)]
    button: Option<ButtonPatch<'a>>,
    /// A button action to run, applied after the other fields.
    action: Option<&'a str>,
}

pub fn apply_patch(body: &[u8]) -> Result<(), &'static str> {
    let (patch, _) = serde_json_core::from_slice::<Patch>(body).map_err(|_| "Invalid JSON")?;

    // Validate pattern names before changing anything.
    let pattern = |p: &Option<StripPatch>| -> Result<Option<Pattern>, &'static str> {
        match p.as_ref().and_then(|p| p.pattern) {
            Some(name) => Pattern::from_name(name).map(Some).ok_or("Unknown pattern"),
            None => Ok(None),
        }
    };
    let zones = [&patch.left, &patch.right, &patch.top];
    let mut patterns = [None; ZONES];
    for (p, zone) in patterns.iter_mut().zip(zones) {
        *p = pattern(zone)?;
    }
    let action = match patch.action {
        Some(name) => Some(Action::from_name(name).ok_or("Unknown action")?),
        None => None,
    };
    let mut cycle = None;
    let mut actions = [None; GESTURES];
    if let Some(b) = &patch.button {
        if let Some(names) = &b.cycle {
            let mut mask = 0u32;
            for name in names {
                mask |= 1 << Pattern::from_name(name).ok_or("Unknown pattern")? as u32;
            }
            cycle = Some(mask);
        }
        let names = [b.single, b.double, b.triple, b.hold1, b.hold3, b.hold6];
        for (action, name) in actions.iter_mut().zip(names) {
            if let Some(name) = name {
                *action = Some(Action::from_name(name).ok_or("Unknown action")?);
            }
        }
    }

    state::update_settings(|s: &mut Settings| {
        // Choosing a pattern switches the LEDs on, unless the request says otherwise.
        if let Some(v) = patch
            .on
            .or(patterns.iter().any(Option::is_some).then_some(true))
        {
            s.on = v;
        }
        if let Some(mask) = cycle {
            s.button.cycle = mask;
        }
        for (current, new) in s.button.actions.iter_mut().zip(actions) {
            if let Some(action) = new {
                *current = action;
            }
        }
        if let Some(v) = patch.brightness {
            s.brightness = byte(v);
        }
        if let Some(v) = patch.power_limit_ma {
            s.power_limit_ma = v.min(MAX_POWER_LIMIT_MA as u32) as u16;
        }
        if let Some(v) = patch.link {
            s.link = v;
        }
        for (i, zone) in zones.into_iter().enumerate() {
            if let Some(p) = zone {
                apply_zone(&mut s.zones[i], p, patterns[i]);
            }
        }
        if let Some(action) = action {
            button::apply(s, action);
        }
    });
    Ok(())
}

fn apply_zone(s: &mut StripSettings, p: &StripPatch, pattern: Option<Pattern>) {
    if let Some(pattern) = pattern {
        s.pattern = pattern;
    }
    if let Some(v) = p.brightness {
        s.brightness = byte(v);
    }
    for (i, v) in [p.r, p.g, p.b].into_iter().enumerate() {
        if let Some(v) = v {
            s.color[i] = byte(v);
        }
    }
    if let Some(v) = p.speed {
        s.speed = byte(v);
    }
    if let Some(v) = p.density {
        s.density = v.clamp(1, 100) as u8;
    }
}

fn byte(v: u32) -> u8 {
    v.min(255) as u8
}

fn state_json(hostname: &str) -> heapless::String<2048> {
    let s = state::settings();
    let mut out = heapless::String::new();
    let _ = write!(
        out,
        "{{\"on\":{},\"brightness\":{},\"power_limit_ma\":{},\"link\":{}",
        s.on, s.brightness, s.power_limit_ma, s.link
    );
    for (name, strip) in ZONE_NAMES.iter().zip(&s.zones) {
        let _ = write!(
            out,
            ",\"{name}\":{{\"pattern\":\"{}\",\"brightness\":{},\"r\":{},\"g\":{},\"b\":{},\
             \"speed\":{},\"density\":{}}}",
            strip.pattern.name(),
            strip.brightness,
            strip.color[0],
            strip.color[1],
            strip.color[2],
            strip.speed,
            strip.density
        );
    }
    let _ = out.push_str(",\"button\":{\"cycle\":[");
    let enabled = Pattern::ALL
        .iter()
        .enumerate()
        .filter(|(i, _)| s.button.cycle & (1 << i) != 0);
    for (n, (_, p)) in enabled.enumerate() {
        let _ = write!(out, "{}\"{}\"", if n > 0 { "," } else { "" }, p.name());
    }
    let _ = out.push(']');
    for (name, action) in GESTURE_NAMES.iter().zip(&s.button.actions) {
        let _ = write!(out, ",\"{name}\":\"{}\"", action.name());
    }
    let _ = out.push('}');
    let ip = Ipv4Addr::from_bits(STA_IP.load(Ordering::Relaxed));
    let _ = write!(
        out,
        ",\"est_ma\":{},\"rssi\":{},\"uptime_s\":{},\"sta\":{},\"ap\":{},\"ip\":\"{ip}\",\
         \"hostname\":\"{hostname}\",\"patterns\":[",
        EST_MA.load(Ordering::Relaxed),
        RSSI.load(Ordering::Relaxed),
        Instant::now().as_secs(),
        STA_CONNECTED.load(Ordering::Relaxed),
        AP_ACTIVE.load(Ordering::Relaxed),
    );
    for (i, p) in Pattern::ALL.iter().enumerate() {
        let _ = write!(out, "{}\"{}\"", if i > 0 { "," } else { "" }, p.name());
    }
    let _ = out.push_str("]}");
    out
}
