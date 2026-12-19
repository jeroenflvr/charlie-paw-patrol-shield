//! The LED settings shared by the web server, the renderer and flash storage.

use core::cell::RefCell;
use core::sync::atomic::{AtomicBool, AtomicI32, AtomicU32};

use embassy_sync::blocking_mutex::{Mutex, raw::CriticalSectionRawMutex};
use embassy_sync::signal::Signal;

/// The zones of the shield; each has its own settings unless they are linked.
pub const LEFT: usize = 0;
pub const RIGHT: usize = 1;
pub const TOP: usize = 2;
pub const ZONES: usize = 3;
pub const ZONE_NAMES: [&str; ZONES] = ["left", "right", "top"];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Pattern {
    Off,
    Solid,
    Firefighter,
    Police,
    DownToUp,
    Xmas,
    Rainbow,
    Breathe,
    Twinkle,
    Comet,
    Fire,
    Heartbeat,
    PawTeam,
    Larson,
    Chase,
    Marshall,
    Skye,
    Rubble,
    Rocky,
    Zuma,
    Everest,
    Tracker,
    Rex,
    Liberty,
    Ryder,
}

impl Pattern {
    pub const ALL: [Pattern; 25] = [
        Pattern::Off,
        Pattern::Solid,
        Pattern::Firefighter,
        Pattern::Police,
        Pattern::DownToUp,
        Pattern::Xmas,
        Pattern::Rainbow,
        Pattern::Breathe,
        Pattern::Twinkle,
        Pattern::Comet,
        Pattern::Fire,
        Pattern::Heartbeat,
        Pattern::PawTeam,
        Pattern::Larson,
        Pattern::Chase,
        Pattern::Marshall,
        Pattern::Skye,
        Pattern::Rubble,
        Pattern::Rocky,
        Pattern::Zuma,
        Pattern::Everest,
        Pattern::Tracker,
        Pattern::Rex,
        Pattern::Liberty,
        Pattern::Ryder,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Pattern::Off => "off",
            Pattern::Solid => "solid",
            Pattern::Firefighter => "firefighter",
            Pattern::Police => "police",
            Pattern::DownToUp => "down_to_up",
            Pattern::Xmas => "xmas",
            Pattern::Rainbow => "rainbow",
            Pattern::Breathe => "breathe",
            Pattern::Twinkle => "twinkle",
            Pattern::Comet => "comet",
            Pattern::Fire => "fire",
            Pattern::Heartbeat => "heartbeat",
            Pattern::PawTeam => "paw_team",
            Pattern::Larson => "larson",
            Pattern::Chase => "chase",
            Pattern::Marshall => "marshall",
            Pattern::Skye => "skye",
            Pattern::Rubble => "rubble",
            Pattern::Rocky => "rocky",
            Pattern::Zuma => "zuma",
            Pattern::Everest => "everest",
            Pattern::Tracker => "tracker",
            Pattern::Rex => "rex",
            Pattern::Liberty => "liberty",
            Pattern::Ryder => "ryder",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.name() == name)
    }

    fn from_u8(value: u8) -> Option<Self> {
        Self::ALL.get(value as usize).copied()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct StripSettings {
    pub pattern: Pattern,
    /// 0-255.
    pub brightness: u8,
    pub color: [u8; 3],
    /// 0-255, 128 is the natural speed; each 43 steps double or halve it.
    pub speed: u8,
    /// Percentage of LEDs that are lit, evenly spread, 1-100.
    pub density: u8,
}

/// What a button gesture does.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    Nothing,
    /// The next pattern in the cycle list.
    Next,
    Previous,
    /// Switches the LEDs off or back on, keeping all settings.
    OnOff,
    /// Steps the master brightness up, wrapping to the lowest level.
    Brightness,
    /// Toggles whether all edges act as one ring.
    Link,
    /// Shows this pattern.
    Pattern(Pattern),
}

impl Action {
    const NAMES: [(Action, &'static str); 6] = [
        (Action::Nothing, "none"),
        (Action::Next, "next"),
        (Action::Previous, "previous"),
        (Action::OnOff, "on_off"),
        (Action::Brightness, "brightness"),
        (Action::Link, "link"),
    ];

    /// The API name: one of the names above, or a pattern name.
    pub fn name(self) -> &'static str {
        match self {
            Action::Pattern(p) => p.name(),
            _ => Self::NAMES
                .iter()
                .find(|(a, _)| *a == self)
                .map_or("none", |(_, n)| n),
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::NAMES
            .iter()
            .find(|(_, n)| *n == name)
            .map(|(a, _)| *a)
            .or_else(|| Pattern::from_name(name).map(Action::Pattern))
    }

    fn to_u8(self) -> u8 {
        match self {
            Action::Pattern(p) => 64 + p as u8,
            _ => Self::NAMES
                .iter()
                .position(|(a, _)| *a == self)
                .unwrap_or(0) as u8,
        }
    }

    fn from_u8(value: u8) -> Self {
        match value {
            64.. => Pattern::from_u8(value - 64).map_or(Action::Nothing, Action::Pattern),
            _ => Self::NAMES
                .get(value as usize)
                .map_or(Action::Nothing, |(a, _)| *a),
        }
    }
}

/// The button gestures, in the order of `ButtonSettings::actions`.
pub use crate::gestures::{GESTURE_NAMES, GESTURES};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ButtonSettings {
    /// The patterns that next/previous cycle through: bit `n` is `Pattern::ALL[n]`.
    pub cycle: u32,
    pub actions: [Action; GESTURES],
}

impl ButtonSettings {
    pub const DEFAULT: ButtonSettings = ButtonSettings {
        // Everything except "off".
        cycle: ((1u32 << Pattern::ALL.len()) - 1) & !(1 << Pattern::Off as u32),
        actions: [
            Action::Next,
            Action::Previous,
            Action::Pattern(Pattern::Chase),
            Action::OnOff,
            Action::Brightness,
            Action::Nothing,
        ],
    };
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Settings {
    /// Whether the LEDs are on; switching off keeps all other settings.
    pub on: bool,
    /// Master brightness, 0-255.
    pub brightness: u8,
    /// LED current budget in mA; 0 disables the limit.
    pub power_limit_ma: u16,
    /// All zones act as one ring using the left zone's settings.
    pub link: bool,
    pub zones: [StripSettings; ZONES],
    pub button: ButtonSettings,
    /// The button switched the hotspot on; it stays on after a restart.
    pub hotspot: bool,
}

pub const MAX_POWER_LIMIT_MA: u16 = 3000;

impl Settings {
    pub const DEFAULT: Settings = Settings {
        on: true,
        brightness: 128,
        power_limit_ma: 1000,
        link: true,
        zones: [StripSettings {
            pattern: Pattern::Police,
            brightness: 160,
            color: [0, 80, 255],
            speed: 128,
            density: 100,
        }; ZONES],
        button: ButtonSettings::DEFAULT,
        hotspot: false,
    };
}

// Saved formats: v4 adds the hotspot to v3; v3 adds on/off and the button settings to v2; v2
// has three zones, v1 two. Older formats load with the new fields at their defaults and the top
// zone copying the left.
const MAGIC: [u8; 4] = *b"PAW4";
const MAGIC_V3: [u8; 4] = *b"PAW3";
const MAGIC_V2: [u8; 4] = *b"PAW2";
const MAGIC_V1: [u8; 4] = *b"PAW1";
const ZONE_BYTES: usize = 7;
const BUTTON_BYTES: usize = 1 + 4 + GESTURES;
const fn encoded_len(zones: usize, button: bool, hotspot: bool) -> usize {
    MAGIC.len()
        + 4
        + zones * ZONE_BYTES
        + if button { BUTTON_BYTES } else { 0 }
        + hotspot as usize
        + 1
}
pub const ENCODED_LEN: usize = encoded_len(ZONES, true, true);

impl Settings {
    pub fn encode(&self) -> [u8; ENCODED_LEN] {
        let mut out = [0u8; ENCODED_LEN];
        out[..4].copy_from_slice(&MAGIC);
        out[4] = self.brightness;
        out[5..7].copy_from_slice(&self.power_limit_ma.to_le_bytes());
        out[7] = self.link as u8;
        for (i, s) in self.zones.iter().enumerate() {
            let o = 8 + i * ZONE_BYTES;
            out[o..o + ZONE_BYTES].copy_from_slice(&[
                s.pattern as u8,
                s.brightness,
                s.color[0],
                s.color[1],
                s.color[2],
                s.speed,
                s.density,
            ]);
        }
        let o = 8 + ZONES * ZONE_BYTES;
        out[o] = self.on as u8;
        out[o + 1..o + 5].copy_from_slice(&self.button.cycle.to_le_bytes());
        for (i, a) in self.button.actions.iter().enumerate() {
            out[o + 5 + i] = a.to_u8();
        }
        out[o + BUTTON_BYTES] = self.hotspot as u8;
        out[ENCODED_LEN - 1] = checksum(&out[..ENCODED_LEN - 1]);
        out
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let (zones, button, hotspot) = match bytes.get(..4)? {
            m if m == MAGIC => (ZONES, true, true),
            m if m == MAGIC_V3 => (ZONES, true, false),
            m if m == MAGIC_V2 => (ZONES, false, false),
            m if m == MAGIC_V1 => (2, false, false),
            _ => return None,
        };
        let len = encoded_len(zones, button, hotspot);
        if bytes.len() < len || bytes[len - 1] != checksum(&bytes[..len - 1]) {
            return None;
        }
        let mut settings = Settings {
            brightness: bytes[4],
            power_limit_ma: u16::from_le_bytes([bytes[5], bytes[6]]).min(MAX_POWER_LIMIT_MA),
            link: bytes[7] != 0,
            ..Settings::DEFAULT
        };
        for i in 0..zones {
            let b = &bytes[8 + i * ZONE_BYTES..8 + (i + 1) * ZONE_BYTES];
            settings.zones[i] = StripSettings {
                pattern: Pattern::from_u8(b[0])?,
                brightness: b[1],
                color: [b[2], b[3], b[4]],
                speed: b[5],
                density: b[6].clamp(1, 100),
            };
        }
        if zones < ZONES {
            settings.zones[TOP] = settings.zones[LEFT];
        }
        if button {
            let b = &bytes[8 + zones * ZONE_BYTES..];
            settings.on = b[0] != 0;
            settings.button.cycle =
                u32::from_le_bytes([b[1], b[2], b[3], b[4]]) & ((1 << Pattern::ALL.len()) - 1);
            for (i, a) in settings.button.actions.iter_mut().enumerate() {
                *a = Action::from_u8(b[5 + i]);
            }
            if hotspot {
                settings.hotspot = b[BUTTON_BYTES] != 0;
            }
        }
        Some(settings)
    }
}

fn checksum(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0xA5u8, |acc, &b| acc.rotate_left(1) ^ b)
}

pub static SETTINGS: Mutex<CriticalSectionRawMutex, RefCell<Settings>> =
    Mutex::new(RefCell::new(Settings::DEFAULT));

/// Raised whenever the settings change, so they get saved to flash.
pub static SETTINGS_CHANGED: Signal<CriticalSectionRawMutex, ()> = Signal::new();

pub fn settings() -> Settings {
    SETTINGS.lock(|s| *s.borrow())
}

pub fn update_settings(f: impl FnOnce(&mut Settings)) -> Settings {
    let (old, new) = SETTINGS.lock(|s| {
        let mut s = s.borrow_mut();
        let old = *s;
        f(&mut s);
        (old, *s)
    });
    if old != new {
        SETTINGS_CHANGED.signal(());
    }
    new
}

/// Estimated LED current of the last frame, in mA, after the power limit.
pub static EST_MA: AtomicU32 = AtomicU32::new(0);
pub static RSSI: AtomicI32 = AtomicI32::new(0);
pub static STA_CONNECTED: AtomicBool = AtomicBool::new(false);
pub static AP_ACTIVE: AtomicBool = AtomicBool::new(false);
/// Raised by the button to toggle the hotspot.
pub static TOGGLE_HOTSPOT: Signal<CriticalSectionRawMutex, ()> = Signal::new();
/// Raised by the button to flash the LEDs white this many times.
pub static FEEDBACK: Signal<CriticalSectionRawMutex, u8> = Signal::new();
/// The station's IPv4 address (`Ipv4Addr::to_bits`), 0 if none.
pub static STA_IP: AtomicU32 = AtomicU32::new(0);
