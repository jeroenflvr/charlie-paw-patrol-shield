//! The push button on D3: recognizes clicks and holds and runs the configured actions.
//!
//! Gestures: 1-3 quick clicks, or holding for 1, 3 or 6 seconds (decided on release). Holding
//! for 10 seconds toggles the hotspot right away. The LEDs flash white once, twice, three or
//! four times as each hold time is reached.

use embassy_time::{Duration, Instant, Timer};
use esp_hal::gpio::Input;

use crate::state::{self, Action, FEEDBACK, GESTURES, LEFT, Pattern, Settings, TOGGLE_HOTSPOT};

const POLL: Duration = Duration::from_millis(10);
/// The button must read the same for this many polls before a change counts.
const DEBOUNCE_POLLS: u8 = 3;
/// More clicks must follow within this time to count as a double or triple click.
const MULTI_CLICK_GAP: Duration = Duration::from_millis(400);
/// Hold times for the hold gestures and for the hotspot.
const HOLDS: [Duration; 3] = [
    Duration::from_secs(1),
    Duration::from_secs(3),
    Duration::from_secs(6),
];
const HOTSPOT_HOLD: Duration = Duration::from_secs(10);
const BRIGHTNESS_STEPS: [u8; 5] = [32, 64, 128, 192, 255];

const SINGLE: usize = 0;
const HOLD1: usize = 3;

pub async fn run(button: Input<'static>) -> ! {
    // Start as if pressed, so a button that is already down (or a pin stuck low) does nothing
    // until it has been released once.
    let mut pressed = true;
    let mut armed = false;
    let mut warned = false;
    let started = Instant::now();
    let mut stable_polls = 0;
    let mut press_start = Instant::now();
    let mut last_release = Instant::now();
    // Hold times reached by the current press (0-3), 4 once the hotspot was toggled.
    let mut holds_reached = 0;
    let mut clicks = 0usize;
    loop {
        Timer::after(POLL).await;
        let now = Instant::now();
        let reading = button.is_low();
        if reading != pressed {
            stable_polls += 1;
            if stable_polls >= DEBOUNCE_POLLS {
                pressed = reading;
                stable_polls = 0;
                if !armed {
                    // The first change can only be the release.
                    armed = true;
                    continue;
                } else if pressed {
                    log::info!("Button: pressed");
                    press_start = now;
                    holds_reached = 0;
                } else {
                    log::info!(
                        "Button: released after {} ms",
                        (now - press_start).as_millis()
                    );
                    last_release = now;
                    match holds_reached {
                        0 => clicks += 1,
                        1..=3 => {
                            clicks = 0;
                            run_gesture(HOLD1 + holds_reached - 1);
                        }
                        _ => clicks = 0,
                    }
                }
            }
        } else {
            stable_polls = 0;
        }

        if !armed {
            if !warned && now - started >= Duration::from_secs(1) {
                warned = true;
                log::warn!("Button: D3 reads pressed since start-up; ignored until released");
            }
            continue;
        }
        if pressed {
            let held = now - press_start;
            if holds_reached < HOLDS.len() && held >= HOLDS[holds_reached] {
                holds_reached += 1;
                FEEDBACK.signal(holds_reached as u8);
            } else if holds_reached == HOLDS.len() && held >= HOTSPOT_HOLD {
                holds_reached += 1;
                FEEDBACK.signal(4);
                log::info!("Button: toggling the hotspot");
                TOGGLE_HOTSPOT.signal(());
            }
        } else if clicks > 0 {
            let settings = state::settings();
            // Without double/triple click actions, a single click needs no waiting.
            let more_possible = settings.button.actions[SINGLE + clicks.min(3)..SINGLE + 3]
                .iter()
                .any(|a| *a != Action::Nothing);
            if !more_possible || clicks >= 3 || now - last_release >= MULTI_CLICK_GAP {
                run_gesture(SINGLE + clicks.min(3) - 1);
                clicks = 0;
            }
        }
    }
}

fn run_gesture(gesture: usize) {
    debug_assert!(gesture < GESTURES);
    let action = state::settings().button.actions[gesture];
    log::info!(
        "Button: {} -> {}",
        state::GESTURE_NAMES[gesture],
        action.name()
    );
    state::update_settings(|s| apply(s, action));
}

fn apply(s: &mut Settings, action: Action) {
    match action {
        Action::Nothing => return,
        Action::OnOff => {
            s.on = !s.on;
            return;
        }
        Action::Next => {
            if let Some(p) = step(s, 1) {
                show(s, p);
            }
        }
        Action::Previous => {
            if let Some(p) = step(s, -1) {
                show(s, p);
            }
        }
        Action::Pattern(p) => show(s, p),
        Action::Brightness => {
            s.brightness = BRIGHTNESS_STEPS
                .into_iter()
                .find(|&b| b > s.brightness)
                .unwrap_or(BRIGHTNESS_STEPS[0]);
        }
        Action::Link => s.link = !s.link,
    }
    s.on = true;
}

/// The next (or previous) pattern in the cycle list after the one showing.
fn step(s: &Settings, direction: isize) -> Option<Pattern> {
    let count = Pattern::ALL.len() as isize;
    let current = s.zones[LEFT].pattern as isize;
    (1..=count)
        .map(|i| (current + direction * i).rem_euclid(count) as usize)
        .find(|&i| s.button.cycle & (1 << i) != 0)
        .map(|i| Pattern::ALL[i])
}

/// Shows the pattern on the whole shield.
fn show(s: &mut Settings, pattern: Pattern) {
    s.link = true;
    for zone in &mut s.zones {
        zone.pattern = pattern;
    }
}
