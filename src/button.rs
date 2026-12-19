//! The push button on D3: recognizes gestures (see `gestures.rs`) and runs the configured
//! actions. Holding for 10 seconds toggles the hotspot. The LEDs flash white once, twice, three
//! or four times as each hold time is reached.

use embassy_time::{Instant, Timer};
use esp_hal::gpio::Input;

use crate::gestures::{Detector, Event, POLL};
use crate::state::{
    self, Action, FEEDBACK, GESTURE_NAMES, LEFT, Pattern, Settings, TOGGLE_HOTSPOT,
};

const BRIGHTNESS_STEPS: [u8; 5] = [32, 64, 128, 192, 255];

pub async fn run(button: Input<'static>) -> ! {
    let mut detector = Detector::new(Instant::now(), false);
    let mut warned = false;
    loop {
        Timer::after(POLL).await;
        let now = Instant::now();
        let actions = state::settings().button.actions;
        let click_actions = [0, 1, 2].map(|i| actions[i] != Action::Nothing);
        match detector.poll(button.is_low(), now, click_actions) {
            Some(Event::Held(n)) => FEEDBACK.signal(n),
            Some(Event::LongHold) => {
                FEEDBACK.signal(4);
                log::info!("Button: toggling the hotspot");
                TOGGLE_HOTSPOT.signal(());
            }
            Some(Event::Gesture(gesture)) => run_gesture(gesture),
            None => {}
        }
        if !warned && detector.stuck(now) {
            warned = true;
            log::warn!("Button: D3 reads pressed since start-up; ignored until released");
        }
    }
}

/// Runs an action as if it came from the button.
pub fn perform(action: Action) {
    state::update_settings(|s| apply(s, action));
}

fn run_gesture(gesture: usize) {
    let action = state::settings().button.actions[gesture];
    log::info!("Button: {} -> {}", GESTURE_NAMES[gesture], action.name());
    perform(action);
}

pub fn apply(s: &mut Settings, action: Action) {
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
