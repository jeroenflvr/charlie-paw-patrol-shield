//! The LED settings shared by the web server, the renderer and flash storage.

use core::cell::RefCell;
use core::sync::atomic::{AtomicBool, AtomicI32, AtomicU32};

use embassy_sync::blocking_mutex::{Mutex, raw::CriticalSectionRawMutex};
use embassy_sync::signal::Signal;

pub const LEFT: usize = 0;
pub const RIGHT: usize = 1;
pub const STRIP_NAMES: [&str; 2] = ["left", "right"];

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

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Settings {
    /// Master brightness, 0-255.
    pub brightness: u8,
    /// LED current budget in mA; 0 disables the limit.
    pub power_limit_ma: u16,
    /// Both strips act as one 12-LED ring using the left strip's settings.
    pub link: bool,
    pub strips: [StripSettings; 2],
}

pub const MAX_POWER_LIMIT_MA: u16 = 3000;

impl Settings {
    pub const DEFAULT: Settings = Settings {
        brightness: 128,
        power_limit_ma: 1000,
        link: true,
        strips: [StripSettings {
            pattern: Pattern::Police,
            brightness: 160,
            color: [0, 80, 255],
            speed: 128,
            density: 100,
        }; 2],
    };
}

const MAGIC: [u8; 4] = *b"PAW1";
const STRIP_BYTES: usize = 7;
pub const ENCODED_LEN: usize = MAGIC.len() + 4 + 2 * STRIP_BYTES + 1;

impl Settings {
    pub fn encode(&self) -> [u8; ENCODED_LEN] {
        let mut out = [0u8; ENCODED_LEN];
        out[..4].copy_from_slice(&MAGIC);
        out[4] = self.brightness;
        out[5..7].copy_from_slice(&self.power_limit_ma.to_le_bytes());
        out[7] = self.link as u8;
        for (i, s) in self.strips.iter().enumerate() {
            let o = 8 + i * STRIP_BYTES;
            out[o..o + STRIP_BYTES].copy_from_slice(&[
                s.pattern as u8,
                s.brightness,
                s.color[0],
                s.color[1],
                s.color[2],
                s.speed,
                s.density,
            ]);
        }
        out[ENCODED_LEN - 1] = checksum(&out[..ENCODED_LEN - 1]);
        out
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() < ENCODED_LEN
            || bytes[..4] != MAGIC
            || bytes[ENCODED_LEN - 1] != checksum(&bytes[..ENCODED_LEN - 1])
        {
            return None;
        }
        let mut settings = Settings {
            brightness: bytes[4],
            power_limit_ma: u16::from_le_bytes([bytes[5], bytes[6]]).min(MAX_POWER_LIMIT_MA),
            link: bytes[7] != 0,
            ..Settings::DEFAULT
        };
        for (i, s) in settings.strips.iter_mut().enumerate() {
            let b = &bytes[8 + i * STRIP_BYTES..8 + (i + 1) * STRIP_BYTES];
            *s = StripSettings {
                pattern: Pattern::from_u8(b[0])?,
                brightness: b[1],
                color: [b[2], b[3], b[4]],
                speed: b[5],
                density: b[6].clamp(1, 100),
            };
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
/// The station's IPv4 address (`Ipv4Addr::to_bits`), 0 if none.
pub static STA_IP: AtomicU32 = AtomicU32::new(0);
