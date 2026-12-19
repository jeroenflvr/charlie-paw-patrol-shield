//! Recognizes button gestures; shared by the shield and the remote.
//!
//! Gestures: 1-3 quick clicks, or holding for 1, 3 or 6 seconds (decided on release). Holding for
//! 10 seconds counts at once, as a long hold.

use embassy_time::{Duration, Instant};

/// Read the button this often.
pub const POLL: Duration = Duration::from_millis(10);
/// The button must read the same for this many polls before a change counts.
const DEBOUNCE_POLLS: u8 = 3;
/// More clicks must follow within this time to count as a double or triple click.
const MULTI_CLICK_GAP: Duration = Duration::from_millis(400);
/// Hold times for the hold gestures.
const HOLDS: [Duration; 3] = [
    Duration::from_secs(1),
    Duration::from_secs(3),
    Duration::from_secs(6),
];
const LONG_HOLD: Duration = Duration::from_secs(10);

/// The gestures, in the order of their actions.
pub const GESTURES: usize = 6;
pub const GESTURE_NAMES: [&str; GESTURES] =
    ["single", "double", "triple", "hold1", "hold3", "hold6"];
const HOLD1: usize = 3;

pub enum Event {
    /// The button is still down and reached hold time 1, 2 or 3.
    Held(u8),
    /// The button has been down for 10 seconds.
    LongHold,
    /// A finished gesture, an index into `GESTURE_NAMES`.
    Gesture(usize),
}

pub struct Detector {
    pressed: bool,
    armed: bool,
    started: Instant,
    stable_polls: u8,
    press_start: Instant,
    last_release: Instant,
    /// Hold times reached by the current press (0-3), 4 once the long hold counted.
    holds_reached: usize,
    clicks: usize,
}

impl Detector {
    /// A detector for a button that counts as pressed since `now`. Unless `armed`, the press is
    /// ignored, so a button that is already down (or a pin stuck low) does nothing until it has
    /// been released once.
    pub fn new(now: Instant, armed: bool) -> Self {
        Self {
            pressed: true,
            armed,
            started: now,
            stable_polls: 0,
            press_start: now,
            last_release: now,
            holds_reached: 0,
            clicks: 0,
        }
    }

    /// Whether the button has read pressed since start-up without being released.
    pub fn stuck(&self, now: Instant) -> bool {
        !self.armed && now - self.started >= Duration::from_secs(1)
    }

    /// Whether the button is up and no clicks are waiting for more.
    #[allow(dead_code)] // Used by the remote.
    pub fn idle(&self) -> bool {
        !self.pressed && self.clicks == 0
    }

    /// Takes one reading, every `POLL`. `click_actions` says whether 1, 2 and 3 clicks do
    /// something; without double/triple click actions, a single click needs no waiting.
    pub fn poll(&mut self, reading: bool, now: Instant, click_actions: [bool; 3]) -> Option<Event> {
        let mut event = None;
        if reading != self.pressed {
            self.stable_polls += 1;
            if self.stable_polls >= DEBOUNCE_POLLS {
                self.pressed = reading;
                self.stable_polls = 0;
                if !self.armed {
                    // The first change can only be the release.
                    self.armed = true;
                    return None;
                } else if self.pressed {
                    log::info!("Button: pressed");
                    self.press_start = now;
                    self.holds_reached = 0;
                } else {
                    log::info!(
                        "Button: released after {} ms",
                        (now - self.press_start).as_millis()
                    );
                    self.last_release = now;
                    match self.holds_reached {
                        0 => self.clicks += 1,
                        1..=3 => {
                            self.clicks = 0;
                            event = Some(Event::Gesture(HOLD1 + self.holds_reached - 1));
                        }
                        _ => self.clicks = 0,
                    }
                }
            }
        } else {
            self.stable_polls = 0;
        }
        if !self.armed || event.is_some() {
            return event;
        }

        if self.pressed {
            let held = now - self.press_start;
            if self.holds_reached < HOLDS.len() && held >= HOLDS[self.holds_reached] {
                self.holds_reached += 1;
                return Some(Event::Held(self.holds_reached as u8));
            } else if self.holds_reached == HOLDS.len() && held >= LONG_HOLD {
                self.holds_reached += 1;
                return Some(Event::LongHold);
            }
        } else if self.clicks > 0 {
            let more_possible = click_actions[self.clicks.min(3)..].iter().any(|&a| a);
            if !more_possible || self.clicks >= 3 || now - self.last_release >= MULTI_CLICK_GAP {
                let gesture = self.clicks.min(3) - 1;
                self.clicks = 0;
                return Some(Event::Gesture(gesture));
            }
        }
        None
    }
}
