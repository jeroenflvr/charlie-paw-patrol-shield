//! A battery-powered remote for the shield: a XIAO ESP32-C6 on a LiPo with a push button
//! between D2 (GPIO2) and GND and two WS2813 LEDs with their data input on D3 (GPIO21).
//!
//! The button works like the shield's (see `gestures.rs`); each gesture sends the action that
//! the shield has configured for it over encrypted ESP-NOW. At power-on, and after a 10-second
//! hold, the remote asks the shield for its actions and stores them. Between uses it sleeps
//! deeply until the button is pressed.
//!
//! After each command, and after fetching the actions, the remote asks the shield for its
//! settings and shows the shield's pattern on its LEDs until it sleeps: the first LED mirrors
//! the shield's left half, the second its right half. The LEDs flash white as each hold time
//! is reached, green once when the shield received a command but its settings did not come
//! and twice when the actions were fetched, and light red for a second when that failed.

#![no_std]
#![no_main]

extern crate alloc;

#[path = "../../src/espnow_frame.rs"]
#[allow(dead_code)]
mod espnow_frame;
#[path = "../../src/gestures.rs"]
mod gestures;
#[path = "../../src/patterns.rs"]
#[allow(dead_code)]
mod patterns;
#[path = "../../src/state.rs"]
#[allow(dead_code, unused_imports)]
mod state;
mod storage;

use core::cell::Cell;
use core::fmt::Write as _;
use core::sync::atomic::{AtomicBool, Ordering};

use embassy_executor::Spawner;
use embassy_futures::select::{Either4, select4};
use embassy_sync::blocking_mutex::{Mutex, raw::CriticalSectionRawMutex};
use embassy_sync::{channel::Channel, signal::Signal};
use embassy_time::{Duration, Instant, Timer, with_deadline, with_timeout};
use esp_backtrace as _;
use esp_hal::{
    Blocking,
    clock::CpuClock,
    efuse::{self, InterfaceMacAddress},
    flash::Flash,
    gpio::{
        Event as PinEvent, Input, InputConfig, Level, Output, OutputConfig, Pull, WakeupConfig,
    },
    peripherals::LPWR,
    ram,
    rmt::{PulseCode, Rmt, RmtConfig, TxChannel, TxConfig},
    rtc_cntl::{
        SocResetReason,
        sleep::{LowPower, RtcSleepConfig},
    },
    system::reset_reason,
    time::Rate,
    timer::timg::TimerGroup,
};
use esp_radio::esp_now::{BROADCAST_ADDRESS, EspNow, EspNowWifiInterface, PeerInfo};
use esp_radio::wifi::{ControllerConfig, WifiController};
use serde::Deserialize;

use crate::espnow_frame::{CHANNEL, Cipher, MAX_COUNTER, MAX_FRAME};
use crate::gestures::{Detector, Event, GESTURE_NAMES, GESTURES, POLL};
use crate::patterns::Rgb;
use crate::state::{ENCODED_LEN, Settings};
use crate::storage::{Name, Storage, Stored};

esp_bootloader_esp_idf::esp_app_desc!();

const KEY: [u8; 32] = espnow_frame::parse_key(env!("ESPNOW_KEY")).unwrap();
/// Go to sleep once the button has not been used for this long.
const AWAKE_FOR: Duration = Duration::from_secs(5);
const REPLY_TIMEOUT: Duration = Duration::from_millis(300);
const SYNC_TRIES: usize = 5;
const STATE_TRIES: usize = 2;
/// Sends of the same frame; the shield ignores repeats, as their counter is not new.
const SEND_TRIES: usize = 3;
/// The flash records how far the counter is reserved, in blocks of this many messages.
const COUNTER_BLOCK: u64 = 1024;

/// The next message counter, kept through deep sleep so that waking needs no flash write.
#[ram(unstable(rtc_fast, persistent))]
static mut NEXT_COUNTER: u64 = 0;
/// `!NEXT_COUNTER` when it is valid; RTC RAM holds garbage after power-on.
#[ram(unstable(rtc_fast, persistent))]
static mut NEXT_COUNTER_CHECK: u64 = 0;

enum Command {
    Gesture(usize),
    Sync,
}

#[derive(Clone, Copy)]
enum Feedback {
    Flashes(u8, Rgb),
    Failed,
}

static COMMANDS: Channel<CriticalSectionRawMutex, Command, 4> = Channel::new();
static FEEDBACK: Signal<CriticalSectionRawMutex, Feedback> = Signal::new();
/// The remote stays awake while a command is handled or the LED shows feedback.
static RADIO_BUSY: AtomicBool = AtomicBool::new(false);
static LED_BUSY: AtomicBool = AtomicBool::new(false);
/// The shield's settings, to show its pattern.
static SHOW: Signal<CriticalSectionRawMutex, Settings> = Signal::new();
/// Raised before sleeping to switch the LEDs off; `DARK` answers once they are.
static GO_DARK: Signal<CriticalSectionRawMutex, ()> = Signal::new();
static DARK: Signal<CriticalSectionRawMutex, ()> = Signal::new();
/// Whether 1, 2 and 3 clicks do something.
static CLICK_ACTIONS: Mutex<CriticalSectionRawMutex, Cell<[bool; 3]>> =
    Mutex::new(Cell::new([true; 3]));

#[esp_hal::main]
async fn main(spawner: Spawner) -> ! {
    esp_println::logger::init_logger(log::LevelFilter::Info);
    let peripherals = esp_hal::init(esp_hal::Config::default().with_cpu_clock(CpuClock::max()));
    esp_alloc::heap_allocator!(#[ram(reclaimed)] size: esp_bootloader_esp_idf::RECLAIMED_MEMORY_SIZE);
    esp_alloc::heap_allocator!(size: 64 * 1024);
    let timg0 = TimerGroup::new(peripherals.TIMG0);
    esp_rtos::start(timg0.timer0);

    // Watch the button first: after a wake, the press that woke the remote is under way.
    let woke = reset_reason() == Some(SocResetReason::CoreDeepSleep);
    let button = Input::new(
        peripherals.GPIO2,
        InputConfig::default().with_pull(Pull::Up),
    );
    spawner.spawn(button_task(button, peripherals.LPWR, woke).unwrap());
    // The two WS2813 LEDs on D3 (GPIO21).
    let rmt = alloc::boxed::Box::leak(alloc::boxed::Box::new(
        Rmt::new(peripherals.RMT, RmtConfig::default()).unwrap(),
    ));
    let tx_config = TxConfig::default().with_tick_rate(Rate::from_mhz(10));
    let channel = rmt
        .tx_channel(peripherals.RMT_CH0, tx_config)
        .unwrap()
        .with_pin(peripherals.GPIO21);
    spawner.spawn(led_task(Strip { channel }).unwrap());

    // XIAO ESP32-C6 RF switch: GPIO3 low powers it, then GPIO14 high selects the external U.FL
    // antenna.
    let _rf_switch_power = Output::new(peripherals.GPIO3, Level::Low, OutputConfig::default());
    Timer::after(Duration::from_millis(100)).await;
    let _antenna_select = Output::new(peripherals.GPIO14, Level::High, OutputConfig::default());

    let mut storage = Storage::new(Flash::new(peripherals.FLASH, Default::default()).unwrap())
        .expect("no NVS partition");
    let stored = storage.load().unwrap_or_default();
    set_click_actions(&stored);
    // SAFETY: only this task uses the counter statics.
    let (next, check) = unsafe { (NEXT_COUNTER, NEXT_COUNTER_CHECK) };
    let next = if woke && check == !next {
        next
    } else {
        stored.reserved
    };

    let controller = WifiController::new(peripherals.WIFI, ControllerConfig::default()).unwrap();
    let esp_now = controller.esp_now();
    esp_now.set_channel(CHANNEL).unwrap();
    if let Some(shield) = stored.shield {
        add_peer(&esp_now, shield);
    }
    let mac: [u8; 6] = efuse::interface_mac_address(InterfaceMacAddress::Station)
        .as_bytes()
        .try_into()
        .unwrap();
    log::info!(
        "Remote {} on channel {CHANNEL}, {}",
        Mac(&mac),
        if woke {
            "woken by the button"
        } else {
            "powered on"
        }
    );
    match stored.shield {
        Some(shield) => log::info!("Shield {}", Mac(&shield)),
        None => log::info!("Shield not known yet"),
    }
    let mut radio = Radio {
        esp_now,
        cipher: espnow_frame::cipher(&KEY),
        mac,
        storage,
        stored,
        next,
    };

    if !woke {
        let _ = COMMANDS.try_send(Command::Sync);
    }
    loop {
        let command = COMMANDS.receive().await;
        RADIO_BUSY.store(true, Ordering::Relaxed);
        match command {
            Command::Gesture(gesture) => radio.send_action(gesture).await,
            Command::Sync => {
                if radio.sync().await {
                    feedback(Feedback::Flashes(2, GREEN));
                    if let Some(settings) = radio.state().await {
                        SHOW.signal(settings);
                    }
                } else {
                    feedback(Feedback::Failed);
                }
            }
        }
        RADIO_BUSY.store(false, Ordering::Relaxed);
    }
}

fn set_click_actions(stored: &Stored) {
    let actions = [0, 1, 2].map(|i| stored.actions[i] != "none");
    CLICK_ACTIONS.lock(|c| c.set(actions));
}

fn feedback(feedback: Feedback) {
    LED_BUSY.store(true, Ordering::Relaxed);
    FEEDBACK.signal(feedback);
}

fn add_peer(esp_now: &EspNow, mac: [u8; 6]) {
    let peer = PeerInfo {
        interface: EspNowWifiInterface::Station,
        peer_address: mac,
        lmk: None,
        channel: None,
        encrypt: false,
    };
    if let Err(e) = esp_now.add_peer(peer) {
        log::warn!("Cannot add the shield as a peer: {e:?}");
    }
}

/// What all replies start with.
#[derive(Deserialize)]
struct ReplyTo<'a> {
    to: &'a str,
    reply_to: u64,
}

#[derive(Deserialize)]
struct Actions<'a> {
    single: &'a str,
    double: &'a str,
    triple: &'a str,
    hold1: &'a str,
    hold3: &'a str,
    hold6: &'a str,
}

#[derive(Deserialize)]
struct State<'a> {
    state: &'a str,
}

fn decode_state(hex: &str) -> Option<Settings> {
    let hex = hex.as_bytes();
    if hex.len() != 2 * ENCODED_LEN {
        return None;
    }
    let digit = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    let mut bytes = [0u8; ENCODED_LEN];
    for (b, pair) in bytes.iter_mut().zip(hex.chunks(2)) {
        *b = digit(pair[0])? << 4 | digit(pair[1])?;
    }
    Settings::decode(&bytes)
}

struct Radio {
    esp_now: EspNow,
    cipher: Cipher,
    mac: [u8; 6],
    storage: Storage,
    stored: Stored,
    next: u64,
}

impl Radio {
    /// A new message counter; it never repeats, also across restarts.
    fn counter(&mut self) -> Option<u64> {
        if self.next > MAX_COUNTER {
            return None;
        }
        if self.next >= self.stored.reserved {
            let mut stored = self.stored.clone();
            stored.reserved = (self.next + COUNTER_BLOCK).min(MAX_COUNTER + 1);
            if !self.storage.save(&stored) {
                return None;
            }
            self.stored = stored;
        }
        let counter = self.next;
        self.next += 1;
        // SAFETY: only this task uses the counter statics.
        unsafe {
            NEXT_COUNTER = self.next;
            NEXT_COUNTER_CHECK = !self.next;
        }
        Some(counter)
    }

    /// Seals a message with a new counter; returns the counter and the frame length.
    fn seal(&mut self, message: &[u8], frame: &mut [u8; MAX_FRAME]) -> Option<(u64, usize)> {
        let counter = self.counter()?;
        let n = espnow_frame::seal(&self.cipher, &self.mac, counter, message, frame)?;
        Some((counter, n))
    }

    async fn send_action(&mut self, gesture: usize) {
        let action = self.stored.actions[gesture].clone();
        log::info!("{} -> {action}", GESTURE_NAMES[gesture]);
        if action == "none" {
            return;
        }
        let mut json = heapless::String::<64>::new();
        let _ = write!(json, "{{\"action\":\"{action}\"}}");
        let mut frame = [0u8; MAX_FRAME];
        let Some((_, n)) = self.seal(json.as_bytes(), &mut frame) else {
            log::error!("No message counter available");
            feedback(Feedback::Failed);
            return;
        };
        // Unicast frames are acknowledged; broadcasts (before the shield is known) are not.
        let target = self.stored.shield.unwrap_or(BROADCAST_ADDRESS);
        let mut delivered = false;
        for _ in 0..SEND_TRIES {
            delivered = self.esp_now.send_async(&target, &frame[..n]).await.is_ok();
            if delivered && target != BROADCAST_ADDRESS {
                break;
            }
        }
        if delivered {
            match self.state().await {
                Some(settings) => SHOW.signal(settings),
                None => feedback(Feedback::Flashes(1, GREEN)),
            }
        } else {
            log::warn!("The shield did not receive '{action}'");
            feedback(Feedback::Failed);
        }
    }

    /// Sends `request` until a reply to it comes, and returns its sender and what `parse`
    /// makes of it.
    async fn ask<R>(
        &mut self,
        request: &[u8],
        target: [u8; 6],
        tries: usize,
        what: &str,
        parse: impl Fn(&[u8]) -> Option<R>,
    ) -> Option<([u8; 6], R)> {
        let mut me = heapless::String::<12>::new();
        for b in self.mac {
            let _ = write!(me, "{b:02x}");
        }
        let mut frame = [0u8; MAX_FRAME];
        let mut plain = [0u8; MAX_FRAME];
        for attempt in 1..=tries {
            // Every try is a new request, since the shield ignores repeated counters.
            let Some((counter, n)) = self.seal(request, &mut frame) else {
                log::error!("No message counter available");
                return None;
            };
            while self.esp_now.receive().is_some() {}
            log::info!("Asking the shield for its {what} ({attempt}/{tries})");
            if let Err(e) = self.esp_now.send_async(&target, &frame[..n]).await {
                log::warn!("Sending the request failed: {e:?}");
                Timer::after(REPLY_TIMEOUT).await;
                continue;
            }
            let deadline = Instant::now() + REPLY_TIMEOUT;
            while let Ok(received) = with_deadline(deadline, self.esp_now.receive_async()).await {
                let shield = received.info.src_address;
                let Some((_, message)) =
                    espnow_frame::open(&self.cipher, &shield, received.data(), &mut plain)
                else {
                    log::info!(
                        "Ignored a frame from {}: not sealed with ESPNOW_KEY",
                        Mac(&shield)
                    );
                    continue;
                };
                let Ok((reply, _)) = serde_json_core::from_slice::<ReplyTo>(message) else {
                    log::info!("Ignored a frame from {}: not a reply", Mac(&shield));
                    continue;
                };
                if reply.to != me || reply.reply_to != counter {
                    log::info!("Ignored a reply from {} to another request", Mac(&shield));
                    continue;
                }
                let Some(result) = parse(message) else {
                    log::warn!("Ignored a reply from {}: no {what}", Mac(&shield));
                    continue;
                };
                log::info!("Shield {} answered", Mac(&shield));
                return Some((shield, result));
            }
        }
        None
    }

    /// Asks the shield for its button actions and stores them.
    async fn sync(&mut self) -> bool {
        let reply = self
            .ask(
                br#"{"get":"button"}"#,
                BROADCAST_ADDRESS,
                SYNC_TRIES,
                "actions",
                |message| {
                    let (r, _) = serde_json_core::from_slice::<Actions>(message).ok()?;
                    let names = [r.single, r.double, r.triple, r.hold1, r.hold3, r.hold6];
                    Some(names.map(|name| {
                        Name::try_from(name).unwrap_or_else(|_| Name::try_from("none").unwrap())
                    }))
                },
            )
            .await;
        let Some((shield, names)) = reply else {
            log::warn!("The shield did not answer; is its hotspot on?");
            return false;
        };
        let mut stored = self.stored.clone();
        stored.actions = names;
        stored.shield = Some(shield);
        if self.stored.shield != stored.shield {
            if let Some(old) = self.stored.shield {
                let _ = self.esp_now.remove_peer(&old);
            }
            add_peer(&self.esp_now, shield);
        }
        if stored != self.stored {
            self.storage.save(&stored);
        }
        self.stored = stored;
        set_click_actions(&self.stored);
        for (gesture, action) in GESTURE_NAMES.iter().zip(&self.stored.actions) {
            log::info!("{gesture}: {action}");
        }
        true
    }

    /// Asks the shield for its settings.
    async fn state(&mut self) -> Option<Settings> {
        let shield = self.stored.shield?;
        let (_, settings) = self
            .ask(
                br#"{"get":"state"}"#,
                shield,
                STATE_TRIES,
                "state",
                |message| {
                    let (r, _) = serde_json_core::from_slice::<State>(message).ok()?;
                    decode_state(r.state)
                },
            )
            .await?;
        Some(settings)
    }
}

struct Mac<'a>(&'a [u8; 6]);

impl core::fmt::Display for Mac<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let [a, b, c, d, e, g] = self.0;
        write!(f, "{a:02x}:{b:02x}:{c:02x}:{d:02x}:{e:02x}:{g:02x}")
    }
}

#[embassy_executor::task]
async fn button_task(button: Input<'static>, lpwr: LPWR<'static>, woke: bool) {
    let start = Instant::now();
    let mut detector = Detector::new(start, woke);
    let mut last_used = start;
    let mut warned = false;
    loop {
        Timer::after(POLL).await;
        let now = Instant::now();
        let reading = button.is_low();
        if reading {
            last_used = now;
        }
        let click_actions = CLICK_ACTIONS.lock(|c| c.get());
        match detector.poll(reading, now, click_actions) {
            Some(Event::Held(n)) => feedback(Feedback::Flashes(n, WHITE)),
            Some(Event::LongHold) => {
                feedback(Feedback::Flashes(4, WHITE));
                let _ = COMMANDS.try_send(Command::Sync);
            }
            Some(Event::Gesture(gesture)) => {
                debug_assert!(gesture < GESTURES);
                let _ = COMMANDS.try_send(Command::Gesture(gesture));
            }
            None => {}
        }
        if !warned && detector.stuck(now) {
            warned = true;
            log::warn!("Button: D2 reads pressed since start-up; ignored until released");
        }
        let busy = RADIO_BUSY.load(Ordering::Relaxed)
            || LED_BUSY.load(Ordering::Relaxed)
            || !COMMANDS.is_empty();
        if detector.idle() && !busy && now - last_used >= AWAKE_FOR {
            break;
        }
    }
    GO_DARK.signal(());
    let _ = with_timeout(Duration::from_millis(100), DARK.wait()).await;
    sleep(button, lpwr)
}

/// Sleeps until the button is pressed; the wake restarts the program.
fn sleep(mut button: Input<'static>, lpwr: LPWR<'static>) -> ! {
    log::info!("Sleeping until the button is pressed");
    button.listen(PinEvent::LowLevel);
    button
        .apply_wakeup_config(&WakeupConfig::default().with_low_power_path(true))
        .unwrap();
    LowPower::new(lpwr).sleep_deep(RtcSleepConfig::deep())
}

const LEDS: usize = 2;
// Dim, so that the LEDs can run off the XIAO's 3V3 regulator.
const OFF: Rgb = [0, 0, 0];
const WHITE: Rgb = [24, 24, 24];
const GREEN: Rgb = [0, 40, 0];
const RED: Rgb = [40, 0, 0];
/// The shield's colors are scaled to at most this.
const MIRROR_MAX: u16 = 96;
const FRAME_TIME: Duration = Duration::from_millis(20);

// At a 10 MHz tick rate: 0.4 µs high + 0.8 µs low for a 0, 0.8 µs high + 0.4 µs low for a 1.
const ZERO: PulseCode = PulseCode::new(Level::High, 4, Level::Low, 8);
const ONE: PulseCode = PulseCode::new(Level::High, 8, Level::Low, 4);

struct Strip {
    channel: TxChannel<'static, Blocking>,
}

impl Strip {
    /// Sends the colors in GRB order.
    fn write(&mut self, pixels: &[Rgb; LEDS]) {
        let mut codes = [ZERO; LEDS * 24];
        for (led, [r, g, b]) in pixels.iter().enumerate() {
            let bits = u32::from_be_bytes([0, *g, *r, *b]);
            for bit in 0..24 {
                if bits & (1 << (23 - bit)) != 0 {
                    codes[led * 24 + bit] = ONE;
                }
            }
        }
        // The frame is longer than the channel RAM, so the driver refills it while sending.
        let result = critical_section::with(|_| self.channel.transmit(&codes));
        if let Err(e) = result {
            log::warn!("LED transmit failed: {e:?}");
        }
    }

    fn fill(&mut self, color: Rgb) {
        self.write(&[color; LEDS]);
    }
}

/// The shield's left and right halves, each as the brightest of its LEDs per color.
fn mirror(settings: &Settings, now_ms: u64) -> [Rgb; LEDS] {
    let mut frame = [[0; 3]; patterns::LEDS];
    patterns::render(settings, now_ms, &mut frame);
    let mut out = [[0u8; 3]; LEDS];
    for (id, pixel) in frame.iter().enumerate() {
        let x = patterns::x(id);
        let half = match x {
            x if x < 0.0 => 0,
            x if x > 0.0 => 1,
            _ => continue,
        };
        for (o, c) in out[half].iter_mut().zip(pixel) {
            *o = (*o).max(*c);
        }
    }
    out.map(|c| c.map(|v| (v as u16 * MIRROR_MAX / 255) as u8))
}

#[embassy_executor::task]
async fn led_task(mut strip: Strip) {
    strip.fill(OFF);
    let mut showing: Option<Settings> = None;
    loop {
        let tick = async {
            match showing {
                Some(_) => Timer::after(FRAME_TIME).await,
                None => core::future::pending().await,
            }
        };
        match select4(FEEDBACK.wait(), SHOW.wait(), GO_DARK.wait(), tick).await {
            Either4::First(feedback) => {
                play(&mut strip, feedback).await;
                if !FEEDBACK.signaled() {
                    LED_BUSY.store(false, Ordering::Relaxed);
                }
            }
            Either4::Second(settings) => showing = Some(settings),
            Either4::Third(()) => {
                showing = None;
                strip.fill(OFF);
                DARK.signal(());
            }
            Either4::Fourth(()) => {
                if let Some(settings) = &showing {
                    strip.write(&mirror(settings, Instant::now().as_millis()));
                }
            }
        }
    }
}

async fn play(strip: &mut Strip, feedback: Feedback) {
    match feedback {
        Feedback::Flashes(n, color) => {
            for _ in 0..n {
                strip.fill(color);
                Timer::after(Duration::from_millis(100)).await;
                strip.fill(OFF);
                Timer::after(Duration::from_millis(150)).await;
            }
        }
        Feedback::Failed => {
            strip.fill(RED);
            Timer::after(Duration::from_secs(1)).await;
            strip.fill(OFF);
        }
    }
}
