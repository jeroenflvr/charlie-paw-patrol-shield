//! Minimal DNS responders: mDNS (`<hostname>.local`) on the home network and a captive-portal
//! DNS on the fallback access point that answers every name with the shield's address.

use core::net::Ipv4Addr;

use embassy_net::udp::{PacketMetadata, UdpSocket};
use embassy_net::{IpAddress, IpEndpoint, Stack};

const TYPE_A: u16 = 1;
const TYPE_ANY: u16 = 255;
const CLASS_IN: u16 = 1;
const MDNS_ADDR: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);
const MDNS_PORT: u16 = 5353;

pub async fn mdns_responder(stack: Stack<'static>, hostname: &'static str) -> ! {
    let mut rx_meta = [PacketMetadata::EMPTY; 4];
    let mut tx_meta = [PacketMetadata::EMPTY; 4];
    let mut rx_buf = [0u8; 1024];
    let mut tx_buf = [0u8; 512];
    let mut socket = UdpSocket::new(stack, &mut rx_meta, &mut rx_buf, &mut tx_meta, &mut tx_buf);
    socket.bind(MDNS_PORT).unwrap();

    let mut joined = false;
    let mut packet = [0u8; 512];
    let mut answer = [0u8; 512];
    loop {
        stack.wait_config_up().await;
        let Some(config) = stack.config_v4() else {
            continue;
        };
        let ip = config.address.address();
        if !joined {
            match stack.join_multicast_group(MDNS_ADDR) {
                Ok(()) => joined = true,
                Err(e) => log::warn!("mDNS: cannot join the multicast group: {e:?}"),
            }
        }

        let Ok((len, meta)) = socket.recv_from(&mut packet).await else {
            continue;
        };
        let Some(question) = matching_question(&packet[..len], hostname) else {
            continue;
        };
        // Legacy (one-shot) resolvers query from another port and expect a classic unicast
        // reply that echoes the question.
        let legacy = meta.endpoint.port != MDNS_PORT;
        let n = if legacy {
            legacy_answer(&mut answer, &packet[..len], question.end, ip)
        } else {
            mdns_answer(&mut answer, hostname, ip)
        };
        let dest = if legacy || question.unicast {
            meta.endpoint
        } else {
            IpEndpoint::new(IpAddress::Ipv4(MDNS_ADDR), MDNS_PORT)
        };
        if n == 0 {
            continue;
        }
        if let Err(e) = socket.send_to(&answer[..n], dest).await {
            log::warn!("mDNS send failed: {e:?}");
        }
    }
}

pub async fn captive_dns(stack: Stack<'static>, ip: Ipv4Addr) -> ! {
    let mut rx_meta = [PacketMetadata::EMPTY; 4];
    let mut tx_meta = [PacketMetadata::EMPTY; 4];
    let mut rx_buf = [0u8; 1024];
    let mut tx_buf = [0u8; 1024];
    let mut socket = UdpSocket::new(stack, &mut rx_meta, &mut rx_buf, &mut tx_meta, &mut tx_buf);
    socket.bind(53).unwrap();

    let mut packet = [0u8; 512];
    let mut reply = [0u8; 512];
    loop {
        let Ok((len, meta)) = socket.recv_from(&mut packet).await else {
            continue;
        };
        let packet = &packet[..len];
        if len < 12 || packet[2] & 0x80 != 0 || u16::from_be_bytes([packet[4], packet[5]]) == 0 {
            continue;
        }
        let Some((_, end)) = read_name(packet, 12, &mut [0u8; 0]) else {
            continue;
        };
        if end + 4 > len {
            continue;
        }
        let qtype = u16::from_be_bytes([packet[end], packet[end + 1]]);
        let question_end = end + 4;
        let n = if qtype == TYPE_A || qtype == TYPE_ANY {
            legacy_answer(&mut reply, packet, question_end, ip)
        } else {
            // No records of this type: an empty answer is faster for clients than a timeout.
            let n = question_end;
            reply[..n].copy_from_slice(&packet[..n]);
            reply[2] = 0x84 | (packet[2] & 0x01);
            reply[3] = 0x80;
            reply[4..12].copy_from_slice(&[0, 1, 0, 0, 0, 0, 0, 0]);
            n
        };
        if n > 0 {
            let _ = socket.send_to(&reply[..n], meta.endpoint).await;
        }
    }
}

struct Question {
    /// Offset just past the matching question.
    end: usize,
    unicast: bool,
}

/// Finds a question for `<hostname>.local` with type A or ANY.
fn matching_question(packet: &[u8], hostname: &str) -> Option<Question> {
    if packet.len() < 12 || packet[2] & 0x80 != 0 {
        return None;
    }
    let count = u16::from_be_bytes([packet[4], packet[5]]);
    let mut pos = 12;
    let mut name = [0u8; 256];
    for _ in 0..count {
        let (len, end) = read_name(packet, pos, &mut name)?;
        if end + 4 > packet.len() {
            return None;
        }
        let qtype = u16::from_be_bytes([packet[end], packet[end + 1]]);
        let qclass = u16::from_be_bytes([packet[end + 2], packet[end + 3]]);
        pos = end + 4;
        if (qtype == TYPE_A || qtype == TYPE_ANY)
            && qclass & 0x7fff == CLASS_IN
            && is_our_name(&name[..len], hostname)
        {
            return Some(Question {
                end: pos,
                unicast: qclass & 0x8000 != 0,
            });
        }
    }
    None
}

fn is_our_name(name: &[u8], hostname: &str) -> bool {
    let h = hostname.as_bytes();
    name.len() == h.len() + ".local".len()
        && name[..h.len()].eq_ignore_ascii_case(h)
        && name[h.len()..].eq_ignore_ascii_case(b".local")
}

/// Reads a (possibly compressed) name as dotted text into `out` (if it is large enough).
/// Returns the text length and the offset just past the name in the packet.
fn read_name(packet: &[u8], mut pos: usize, out: &mut [u8]) -> Option<(usize, usize)> {
    let mut len = 0;
    let mut end = None;
    for _ in 0..32 {
        let label = *packet.get(pos)? as usize;
        if label == 0 {
            return Some((len, end.unwrap_or(pos + 1)));
        }
        if label & 0xc0 == 0xc0 {
            let target = ((label & 0x3f) << 8) | *packet.get(pos + 1)? as usize;
            end.get_or_insert(pos + 2);
            pos = target;
            continue;
        }
        let text = packet.get(pos + 1..pos + 1 + label)?;
        if !out.is_empty() {
            let dot = usize::from(len > 0);
            out.get_mut(len..len + dot + label).map(|dst| {
                if dot == 1 {
                    dst[0] = b'.';
                }
                dst[dot..].copy_from_slice(text);
            })?;
            len += dot + label;
        }
        pos += 1 + label;
    }
    None
}

/// An unsolicited-style mDNS response: one A record with the cache-flush bit.
fn mdns_answer(out: &mut [u8], hostname: &str, ip: Ipv4Addr) -> usize {
    out[..12].copy_from_slice(&[0, 0, 0x84, 0, 0, 0, 0, 1, 0, 0, 0, 0]);
    let mut n = 12;
    out[n] = hostname.len() as u8;
    out[n + 1..n + 1 + hostname.len()].copy_from_slice(hostname.as_bytes());
    n += 1 + hostname.len();
    out[n..n + 7].copy_from_slice(b"\x05local\x00");
    n += 7;
    n + a_record_tail(&mut out[n..], 0x8001, 120, ip)
}

/// A classic DNS response: the question copied from the query, then one A record pointing at it.
fn legacy_answer(out: &mut [u8], query: &[u8], question_end: usize, ip: Ipv4Addr) -> usize {
    if question_end + 16 > out.len() {
        return 0;
    }
    out[..question_end].copy_from_slice(&query[..question_end]);
    out[2] = 0x84 | (query[2] & 0x01);
    out[3] = 0x80;
    out[4..12].copy_from_slice(&[0, 1, 0, 1, 0, 0, 0, 0]);
    let mut n = question_end;
    out[n..n + 2].copy_from_slice(&[0xc0, 12]);
    n += 2;
    n + a_record_tail(&mut out[n..], CLASS_IN, 60, ip)
}

fn a_record_tail(out: &mut [u8], class: u16, ttl: u32, ip: Ipv4Addr) -> usize {
    out[..2].copy_from_slice(&TYPE_A.to_be_bytes());
    out[2..4].copy_from_slice(&class.to_be_bytes());
    out[4..8].copy_from_slice(&ttl.to_be_bytes());
    out[8..10].copy_from_slice(&4u16.to_be_bytes());
    out[10..14].copy_from_slice(&ip.octets());
    14
}
