//! Renders the patterns into LED colors.
//!
//! Geometry, seen from the front: the shield is an upside-down triangle with 6 LEDs on each
//! side and 5 on the top edge. Rows run from 0 (the top edge) to 6 (the side LEDs nearest the
//! bottom tip). Linked
//! zones form one clockwise ring: the top edge left to right, the right side down, the left
//! side up.

use crate::state::{LEFT, Pattern, RIGHT, Settings, StripSettings, TOP, ZONES};

/// LEDs on each side, and on the top edge.
const SIDE_LEDS: usize = 6;
const TOP_LEDS: usize = 5;
pub const LEDS: usize = 2 * SIDE_LEDS + TOP_LEDS;
const _: () = assert!(ZONES == 3);
/// The top edge plus the rows of side LEDs.
const ROWS: usize = SIDE_LEDS + 1;
pub type Rgb = [u8; 3];
/// The colors in chain order, as sent to the strip.
pub type Frame = [Rgb; LEDS];

/// The wiring: zone and position for each LED in chain order. Positions run top to bottom
/// on the sides and left to right on the top edge.
const fn wiring() -> [(usize, usize); LEDS] {
    let mut map = [(0, 0); LEDS];
    let mut k = 0;
    while k < TOP_LEDS {
        map[k] = (TOP, k);
        k += 1;
    }
    k = 0;
    while k < SIDE_LEDS {
        map[TOP_LEDS + k] = (RIGHT, k);
        map[TOP_LEDS + SIDE_LEDS + k] = (LEFT, SIDE_LEDS - 1 - k);
        k += 1;
    }
    map
}
const WIRING: [(usize, usize); LEDS] = wiring();

/// Estimated current per color channel at full output, and the idle current per LED, in µA.
const CHANNEL_UA: u32 = 16_000;
const IDLE_UA: u32 = 600;

/// One LED as seen by a pattern.
#[derive(Clone, Copy)]
struct Led {
    /// Position along the group: within the zone, or around the ring when linked.
    j: usize,
    /// Number of LEDs in the group: the zone length, or all LEDs when linked.
    n: usize,
    /// 0 for the top edge, 1-6 for the side LEDs from top to bottom.
    row: usize,
    /// Horizontal position from -1 (left) to 1 (right).
    x: f32,
    zone: usize,
    /// Unique per LED, to seed random effects.
    id: u32,
}

impl Led {
    fn new(id: usize, link: bool) -> Self {
        let (zone, k) = WIRING[id];
        let ring = match zone {
            TOP => k,
            RIGHT => TOP_LEDS + k,
            _ => LEDS - 1 - k,
        };
        let (row, x) = match zone {
            // The middle LED of the top edge is at x = 0.
            TOP => (0, (k as f32 - (TOP_LEDS - 1) as f32 / 2.0) / 3.0),
            // The sides narrow toward the bottom tip.
            RIGHT => (k + 1, 1.0 - k as f32 / SIDE_LEDS as f32),
            _ => (k + 1, k as f32 / SIDE_LEDS as f32 - 1.0),
        };
        let zone_len = if zone == TOP { TOP_LEDS } else { SIDE_LEDS };
        let (j, n) = if link { (ring, LEDS) } else { (k, zone_len) };
        Led {
            j,
            n,
            row,
            x,
            zone,
            id: id as u32,
        }
    }

    /// 0 at the bottom tip, increasing upward.
    fn height(self) -> f32 {
        (ROWS - 1 - self.row) as f32
    }
}

/// Renders a frame at `now_ms` and returns the estimated current in mA.
pub fn render(settings: &Settings, now_ms: u64, frame: &mut Frame) -> u32 {
    if !settings.on {
        *frame = [[0; 3]; LEDS];
        return limit_power(frame, 0);
    }
    for (id, pixel) in frame.iter_mut().enumerate() {
        let led = Led::new(id, settings.link);
        let s = &settings.zones[if settings.link { LEFT } else { led.zone }];
        *pixel = shade(s, settings.brightness, led, now_ms);
    }
    limit_power(frame, settings.power_limit_ma)
}

fn shade(s: &StripSettings, master: u8, led: Led, now_ms: u64) -> Rgb {
    if !density_lit(led.j, led.n, s.density) {
        return [0; 3];
    }
    let t = phase_seconds(now_ms, s.speed);
    let [r, g, b] = pattern_color(s, led, t);
    let scale = s.brightness as u32 * master as u32;
    let out = |c: f32| -> u8 {
        let v = (clamp01(c) * 255.0 + 0.5) as u32;
        // Gamma 2 so fades look even to the eye.
        ((v * v * scale) / (255 * 255 * 255)) as u8
    };
    [out(r), out(g), out(b)]
}

/// Lights `density` percent of the LEDs, spread evenly.
fn density_lit(j: usize, n: usize, density: u8) -> bool {
    let k = ((n * density.clamp(1, 100) as usize + 50) / 100).max(1);
    (j * k) / n != ((j + 1) * k) / n
}

/// Animation time in seconds; speed 128 is real time, each 43 steps double or halve it.
fn phase_seconds(now_ms: u64, speed: u8) -> f32 {
    let e = (speed as i32 - 128) * 3; // in 1/128 octave
    let octave = e.div_euclid(128);
    let frac = e.rem_euclid(128) as u64;
    // 2^x ≈ 1 + x for the fraction of an octave; good enough for a speed slider.
    let mut scaled = now_ms * (128 + frac);
    if octave >= 0 {
        scaled <<= octave;
    } else {
        scaled >>= -octave;
    }
    // Wrap long uptimes so the f32 keeps millisecond resolution; 3600 s is a whole number of
    // periods for all patterns.
    ((scaled / 128) % 3_600_000) as f32 / 1000.0
}

fn pattern_color(s: &StripSettings, led: Led, t: f32) -> [f32; 3] {
    let color = rgbf(s.color);
    let height = led.height();
    match s.pattern {
        Pattern::Off => [0.0; 3],
        Pattern::Solid => color,
        Pattern::Firefighter => firefighter(led, t),
        Pattern::Police => police(led, t),
        Pattern::DownToUp => {
            let c = frac(t / 2.0);
            let level = if c < 0.6 {
                c / 0.6 * (ROWS as f32 + 0.5)
            } else {
                ROWS as f32 + 1.0
            };
            let fade = if c > 0.8 { 1.0 - (c - 0.8) / 0.2 } else { 1.0 };
            scale(color, clamp01(level - height) * fade)
        }
        Pattern::Xmas => xmas(led, t),
        Pattern::Rainbow => hsv(led.j as f32 / led.n as f32 + t * 0.2, 1.0),
        Pattern::Breathe => scale(color, 0.06 + 0.94 * wave(t / 4.0)),
        Pattern::Twinkle => {
            let h = hash(led.id * 7919);
            let period = 1.5 + (h % 1000) as f32 / 400.0;
            let offset = (h >> 10) as f32 / 1024.0;
            let v = wave(t / period + offset);
            scale(color, 0.03 + 0.97 * v * v * v)
        }
        Pattern::Comet => {
            let n = led.n as f32;
            let head = frac(t * 0.6) * n;
            let behind = modulo(head - led.j as f32, n);
            let v = clamp01(1.0 - behind / (n * 0.6));
            let v = v * v;
            mix(scale(color, v), [1.0; 3], v * v * v * 0.5)
        }
        Pattern::Fire => fire(led, t),
        Pattern::Heartbeat => {
            let c = frac(t / 1.2);
            let v = pulse(c, 0.0, 0.16).max(0.65 * pulse(c, 0.22, 0.42));
            scale(color, 0.04 + 0.96 * v)
        }
        Pattern::PawTeam => paw_team(led, t),
        Pattern::Larson => {
            let n = led.n as f32;
            let pos = triangle(t * 0.5) * (n - 1.0);
            let d = (led.j as f32 - pos).abs();
            let v = clamp01(1.0 - d / 1.6);
            scale(color, v * v)
        }
        Pattern::Chase => pup_chase(led, t),
        Pattern::Marshall => pup_marshall(led, t),
        Pattern::Skye => pup_skye(led, t),
        Pattern::Rubble => pup_rubble(led, t),
        Pattern::Rocky => pup_rocky(led, t),
        Pattern::Zuma => pup_zuma(led, t),
        Pattern::Everest => pup_everest(led, t),
        Pattern::Tracker => pup_tracker(led, t),
        Pattern::Rex => pup_rex(led, t),
        Pattern::Liberty => pup_liberty(led, t),
        Pattern::Ryder => pup_ryder(led, t),
    }
}

/// Red and white strobes, then a rotating red beacon.
fn firefighter(led: Led, t: f32) -> [f32; 3] {
    const RED: [f32; 3] = [1.0, 0.0, 0.0];
    let c = frac(t);
    if in_flash(c, 0.0) || in_flash(c, 0.12) {
        return [1.0; 3];
    }
    if in_flash(c, 0.30) || in_flash(c, 0.42) {
        return RED;
    }
    let a = frac(t * 1.5);
    let pos = led.j as f32 / led.n as f32;
    let mut d = (pos - a).abs();
    d = d.min(1.0 - d);
    let v = clamp01(1.0 - d * led.n as f32 / 2.0);
    scale(RED, 0.05 + 0.95 * v * v)
}

/// Left half red, right half blue (the top edge is split in the middle): each strobes three
/// times in its half of the cycle.
fn police(led: Led, t: f32) -> [f32; 3] {
    let c = frac(t);
    let flashing = |start: f32| (0..3).any(|k| in_flash(c, start + 0.12 * k as f32));
    // The LED in the middle of the top edge (x = 0) joins both halves.
    if led.x <= 0.0 && flashing(0.0) {
        [1.0, 0.0, 0.0]
    } else if led.x >= 0.0 && flashing(0.5) {
        [0.0, 0.1, 1.0]
    } else {
        [0.0; 3]
    }
}

/// Red, green and white bands circling around, with white sparkles.
fn xmas(led: Led, t: f32) -> [f32; 3] {
    const PALETTE: [[f32; 3]; 3] = [[1.0, 0.0, 0.0], [0.0, 0.8, 0.0], [1.0, 0.7, 0.3]];
    let x = modulo(led.j as f32 + t * 1.5, PALETTE.len() as f32);
    let band = x as usize % PALETTE.len();
    let f = frac(x);
    let edge = clamp01(f.min(1.0 - f) * 4.0);
    let mut c = scale(PALETTE[band], 0.25 + 0.75 * smooth(edge));
    let slot = (t * 4.0) as u32;
    let h = hash(slot.wrapping_mul(31) ^ (led.id * 131));
    if h.is_multiple_of(14) {
        let sparkle = 1.0 - frac(t * 4.0);
        c = mix(c, [1.0; 3], sparkle);
    }
    c
}

/// Flickering flames, hotter at the bottom of the shield.
fn fire(led: Led, t: f32) -> [f32; 3] {
    let seed = led.id * 7;
    let n = noise(seed, t * 7.0);
    let bottom = (led.row + 1) as f32 / ROWS as f32;
    let heat = clamp01(0.25 + 0.55 * n + 0.35 * bottom - 0.15);
    [
        clamp01(heat * 1.6),
        clamp01((heat - 0.35) * 1.2) * 0.7,
        clamp01((heat - 0.85) * 3.0) * 0.3,
    ]
}

/// The pups' colors wiping down the shield, one after the other.
fn paw_team(led: Led, t: f32) -> [f32; 3] {
    const PUPS: [[f32; 3]; 6] = [
        [0.0, 0.25, 1.0], // Chase
        [1.0, 0.05, 0.0], // Marshall
        [1.0, 0.2, 0.55], // Skye
        [1.0, 0.65, 0.0], // Rubble
        [0.15, 0.8, 0.0], // Rocky
        [1.0, 0.3, 0.0],  // Zuma
    ];
    let step = t / 2.0;
    let i = step as usize % PUPS.len();
    let prev = (i + PUPS.len() - 1) % PUPS.len();
    let wipe = clamp01(frac(step) / 0.35) * (ROWS as f32 + 1.0);
    let v = clamp01(wipe - led.row as f32);
    mix(PUPS[prev], PUPS[i], v)
}

// The pups' two-tone uniform colors.
const CHASE: [[f32; 3]; 2] = [[0.0, 0.2, 1.0], [1.0, 0.75, 0.0]];
const MARSHALL: [[f32; 3]; 2] = [[1.0, 0.02, 0.0], [1.0, 0.6, 0.0]];
const SKYE: [[f32; 3]; 2] = [[1.0, 0.15, 0.45], [0.5, 0.0, 1.0]];
const RUBBLE: [[f32; 3]; 2] = [[1.0, 0.75, 0.0], [0.0, 0.35, 1.0]];
const ROCKY: [[f32; 3]; 2] = [[0.1, 0.8, 0.0], [1.0, 0.35, 0.0]];
const ZUMA: [[f32; 3]; 2] = [[1.0, 0.3, 0.0], [0.0, 0.45, 1.0]];
const EVEREST: [[f32; 3]; 2] = [[0.0, 0.8, 0.6], [0.55, 0.0, 1.0]];
const TRACKER: [[f32; 3]; 2] = [[0.25, 0.7, 0.0], [1.0, 0.55, 0.15]];
const REX: [[f32; 3]; 2] = [[0.0, 0.9, 0.3], [1.0, 0.4, 0.0]];
const LIBERTY: [[f32; 3]; 2] = [[0.6, 0.0, 1.0], [1.0, 0.7, 0.0]];
const RYDER: [[f32; 3]; 2] = [[1.0, 0.35, 0.0], [1.0, 1.0, 1.0]];

/// Police strobes: one side flashes blue while the other flashes yellow, then they swap.
fn pup_chase(led: Led, t: f32) -> [f32; 3] {
    let c = frac(t);
    let first_half = c < 0.5;
    let local = if first_half { c } else { c - 0.5 };
    if !(0..3).any(|k| in_flash(local, 0.12 * k as f32)) {
        return [0.0; 3];
    }
    let blue_side = if first_half { LEFT } else { RIGHT };
    let side = if led.x < 0.0 { LEFT } else { RIGHT };
    // The LED in the middle of the top edge is always blue.
    if side == blue_side || led.x == 0.0 {
        CHASE[0]
    } else {
        CHASE[1]
    }
}

/// A red blaze flickering into yellow, hotter at the bottom.
fn pup_marshall(led: Led, t: f32) -> [f32; 3] {
    let n = noise(led.id * 13, t * 8.0);
    let bottom = (led.row + 1) as f32 / ROWS as f32;
    let heat = clamp01(0.2 + 0.6 * n + 0.3 * bottom);
    scale(
        mix(MARSHALL[0], MARSHALL[1], heat * heat),
        0.25 + 0.75 * heat,
    )
}

/// A pink jet swooshing around with a purple vapor trail.
fn pup_skye(led: Led, t: f32) -> [f32; 3] {
    let n = led.n as f32;
    let head = frac(t * 0.8) * n;
    let behind = modulo(head - led.j as f32, n) / n;
    let trail = clamp01(1.0 - behind * 1.4);
    let c = mix(SKYE[1], SKYE[0], trail * trail);
    scale(c, 0.06 + 0.94 * trail)
}

/// Construction warning lights: top and bottom halves flash yellow in turn over a blue glow.
fn pup_rubble(led: Led, t: f32) -> [f32; 3] {
    let top = led.row < ROWS.div_ceil(2);
    let c = frac(t * 1.5);
    let on = if top { c < 0.5 } else { c >= 0.5 };
    if on && frac(c * 2.0) < 0.7 {
        RUBBLE[0]
    } else {
        scale(RUBBLE[1], 0.15)
    }
}

/// Recycling arrows: three green segments spinning with orange gaps.
fn pup_rocky(led: Led, t: f32) -> [f32; 3] {
    let n = led.n as f32;
    let pos = modulo(led.j as f32 + t * 3.0, n) / n * 3.0;
    if frac(pos) < 0.65 {
        ROCKY[0]
    } else {
        scale(ROCKY[1], 0.6)
    }
}

/// Rising and falling water with an orange buoy bobbing on the surface.
fn pup_zuma(led: Led, t: f32) -> [f32; 3] {
    let height = led.height();
    let side_shift = led.x * 0.15;
    let level = 1.0 + 4.0 * wave(t / 4.0 + side_shift);
    let d = height - level;
    if d.abs() < 0.6 {
        ZUMA[0]
    } else if d < 0.0 {
        let shimmer = noise(led.id * 5, t * 3.0);
        scale(ZUMA[1], 0.35 + 0.65 * shimmer)
    } else {
        [0.0; 3]
    }
}

/// Snowflakes falling over a teal and purple mountain glow.
fn pup_everest(led: Led, t: f32) -> [f32; 3] {
    let base = scale(
        mix(EVEREST[0], EVEREST[1], led.row as f32 / (ROWS - 1) as f32),
        0.3,
    );
    let mut flake: f32 = 0.0;
    for k in 0..2 {
        // Each side is one column of falling snow; every top LED is its own column.
        let column = if led.zone == TOP {
            led.id
        } else {
            led.zone as u32
        };
        let offset = (hash(column * 31 + k) % 1000) as f32 / 1000.0;
        let pos = frac(t * 0.35 + offset + k as f32 * 0.5) * (ROWS as f32 + 2.0) - 1.0;
        flake = flake.max(clamp01(1.0 - (led.row as f32 - pos).abs()));
    }
    mix(base, [1.0; 3], flake * flake)
}

/// Jungle leaves rustling, with fireflies blinking in between.
fn pup_tracker(led: Led, t: f32) -> [f32; 3] {
    let seed = led.id * 17;
    let leaves = scale(TRACKER[0], 0.25 + 0.6 * noise(seed, t * 1.5));
    let slot = (t * 2.0) as u32;
    if hash(slot.wrapping_mul(97) ^ seed).is_multiple_of(9) {
        mix(leaves, TRACKER[1], wave(frac(t * 2.0)))
    } else {
        leaves
    }
}

/// Dinosaur stomps: an orange shock wave runs up from the bottom, then fades to green.
fn pup_rex(led: Led, t: f32) -> [f32; 3] {
    let height = led.height();
    let c = frac(t / 1.4);
    let d = c - height * 0.04;
    let stomp = if d >= 0.0 {
        clamp01(1.0 - d * 3.5)
    } else {
        0.0
    };
    mix(scale(REX[0], 0.5), REX[1], stomp)
}

/// City lights: a golden scanner racing over purple.
fn pup_liberty(led: Led, t: f32) -> [f32; 3] {
    let n = led.n as f32;
    let pos = triangle(t * 0.9) * (n - 1.0);
    let v = clamp01(1.0 - (led.j as f32 - pos).abs() / 1.5);
    mix(scale(LIBERTY[0], 0.35), LIBERTY[1], v * v)
}

/// A lighthouse beam sweeping over Ryder's glowing orange.
fn pup_ryder(led: Led, t: f32) -> [f32; 3] {
    let pos = led.j as f32 / led.n as f32;
    let mut d = (pos - frac(t * 0.5)).abs();
    d = d.min(1.0 - d);
    let beam = clamp01(1.0 - d * led.n as f32 / 1.5);
    mix(
        scale(RYDER[0], 0.3 + 0.3 * wave(t / 3.0)),
        RYDER[1],
        beam * beam,
    )
}

/// Scales the frame down to the power budget and returns the estimated current in mA.
fn limit_power(frame: &mut Frame, limit_ma: u16) -> u32 {
    let sum: u32 = frame.iter().flatten().map(|&c| c as u32).sum();
    let leds = LEDS as u32;
    let idle = leds * IDLE_UA;
    let mut ua = idle + sum * (CHANNEL_UA / 255);
    let limit_ua = limit_ma as u32 * 1000;
    if limit_ma > 0 && ua > limit_ua && limit_ua > idle {
        let budget = (limit_ua - idle) as u64;
        let used = (ua - idle) as u64;
        for c in frame.iter_mut().flatten() {
            *c = (*c as u64 * budget / used) as u8;
        }
        let sum: u32 = frame.iter().flatten().map(|&c| c as u32).sum();
        ua = idle + sum * (CHANNEL_UA / 255);
    }
    ua.div_ceil(1000)
}

fn in_flash(c: f32, start: f32) -> bool {
    (start..start + 0.06).contains(&c)
}

/// A smooth bump from `start` to `end`, zero elsewhere.
fn pulse(c: f32, start: f32, end: f32) -> f32 {
    if (start..end).contains(&c) {
        wave((c - start) / (end - start))
    } else {
        0.0
    }
}

fn rgbf(c: [u8; 3]) -> [f32; 3] {
    c.map(|v| v as f32 / 255.0)
}

fn scale(c: [f32; 3], v: f32) -> [f32; 3] {
    c.map(|x| x * v)
}

fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t)
}

fn clamp01(x: f32) -> f32 {
    x.clamp(0.0, 1.0)
}

/// Fractional part of a non-negative number.
fn frac(x: f32) -> f32 {
    x - (x as u32) as f32
}

fn smooth(x: f32) -> f32 {
    x * x * (3.0 - 2.0 * x)
}

/// 0 → 1 → 0 over one period, linear.
fn triangle(x: f32) -> f32 {
    let p = frac(x);
    if p < 0.5 { p * 2.0 } else { 2.0 - p * 2.0 }
}

/// 0 → 1 → 0 over one period, smooth like a raised cosine.
fn wave(x: f32) -> f32 {
    smooth(triangle(x))
}

fn hsv(h: f32, s: f32) -> [f32; 3] {
    let h = frac(h) * 6.0;
    let i = h as u32;
    let f = h - i as f32;
    let (p, q, u) = (1.0 - s, 1.0 - s * f, 1.0 - s * (1.0 - f));
    match i {
        0 => [1.0, u, p],
        1 => [q, 1.0, p],
        2 => [p, 1.0, u],
        3 => [p, q, 1.0],
        4 => [u, p, 1.0],
        _ => [1.0, p, q],
    }
}

fn hash(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^ (x >> 16)
}

/// Smooth value noise in 0..1.
fn noise(seed: u32, x: f32) -> f32 {
    let i = x as u32;
    let a = (hash(seed.wrapping_mul(0x9e37_79b9) ^ i) & 0xffff) as f32 / 65535.0;
    let b = (hash(seed.wrapping_mul(0x9e37_79b9) ^ (i + 1)) & 0xffff) as f32 / 65535.0;
    a + (b - a) * smooth(frac(x))
}

/// `x` modulo `n`, always in `0..n`.
fn modulo(x: f32, n: f32) -> f32 {
    let r = x - n * ((x / n) as i32 as f32);
    if r < 0.0 { r + n } else { r }
}
