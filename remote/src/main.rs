//! A battery-powered remote for the shield: a XIAO ESP32-C6 on a LiPo with a push button
//! between D2 (GPIO2) and GND.
//!
//! The button works like the shield's (see `gestures.rs`); each gesture sends the action that
//! the shield has configured for it over encrypted ESP-NOW. At power-on, and after a 10-second
//! hold, the remote asks the shield for its actions and stores them. Between uses it sleeps
//! deeply until the button is pressed. The board LED flashes as each hold time is reached,
//! flashes once when the shield received a command and twice when the actions were fetched,
//! and lights for a second when that failed.

#![no_std]
#![no_main]

#[path = "../../src/espnow_frame.rs"]
#[allow(dead_code)]
mod espnow_frame;
#[path = "../../src/gestures.rs"]
mod gestures;
mod storage;

use core::cell::Cell;
use core::fmt::Write as _;
use core::sync::atomic::{AtomicBool, Ordering};

use embassy_executor::Spawner;
use embassy_sync::blocking_mutex::{Mutex, raw::CriticalSectionRawMutex};
use embassy_sync::{channel::Channel, signal::Signal};
use embassy_time::{Duration, Instant, Timer, with_deadline};
use esp_backtrace as _;
use esp_hal::{
    clock::CpuClock,
    efuse::{self, InterfaceMacAddress},
    flash::Flash,
    gpio::{
        Event as PinEvent, Input, InputConfig, Level, Output, OutputConfig, Pull, WakeupConfig,
    },
    peripherals::LPWR,
    ram,
    rtc_cntl::{
        SocResetReason,
        sleep::{LowPower, RtcSleepConfig},
    },
    system::reset_reason,
    timer::timg::TimerGroup,
};
use esp_radio::esp_now::{BROADCAST_ADDRESS, EspNow, EspNowWifiInterface, PeerInfo};
use esp_radio::wifi::{ControllerConfig, WifiController};
use serde::Deserialize;

use crate::espnow_frame::{CHANNEL, Cipher, MAX_COUNTER, MAX_FRAME};
use crate::gestures::{Detector, Event, GESTURE_NAMES, GESTURES, POLL};
use crate::storage::{Name, Storage, Stored};

esp_bootloader_esp_idf::esp_app_desc!();

const KEY: [u8; 32] = espnow_frame::parse_key(env!("ESPNOW_KEY")).unwrap();
/// Go to sleep once the button has not been used for this long.
const AWAKE_FOR: Duration = Duration::from_secs(5);
const REPLY_TIMEOUT: Duration = Duration::from_millis(300);
const SYNC_TRIES: usize = 5;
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
    Flashes(u8),
    Failed,
}

static COMMANDS: Channel<CriticalSectionRawMutex, Command, 4> = Channel::new();
static FEEDBACK: Signal<CriticalSectionRawMutex, Feedback> = Signal::new();
/// The remote stays awake while a command is handled or the LED shows feedback.
static RADIO_BUSY: AtomicBool = AtomicBool::new(false);
static LED_BUSY: AtomicBool = AtomicBool::new(false);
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
    // The XIAO's user LED lights when driven low.
    let led = Output::new(peripherals.GPIO15, Level::High, OutputConfig::default());
    spawner.spawn(led_task(led).unwrap());

    // XIAO ESP32-C6 RF switch: GPIO3 low powers it, then GPIO14 low selects the onboard antenna.
    let _rf_switch_power = Output::new(peripherals.GPIO3, Level::Low, OutputConfig::default());
    Timer::after(Duration::from_millis(100)).await;
    let _antenna_select = Output::new(peripherals.GPIO14, Level::Low, OutputConfig::default());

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
                let ok = radio.sync().await;
                feedback(if ok {
                    Feedback::Flashes(2)
                } else {
                    Feedback::Failed
                });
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

#[derive(Deserialize)]
struct Reply<'a> {
    to: &'a str,
    reply_to: u64,
    single: &'a str,
    double: &'a str,
    triple: &'a str,
    hold1: &'a str,
    hold3: &'a str,
    hold6: &'a str,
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
            feedback(Feedback::Flashes(1));
        } else {
            log::warn!("The shield did not receive '{action}'");
            feedback(Feedback::Failed);
        }
    }

    /// Asks the shield for its button actions and stores them.
    async fn sync(&mut self) -> bool {
        let mut me = heapless::String::<12>::new();
        for b in self.mac {
            let _ = write!(me, "{b:02x}");
        }
        let mut frame = [0u8; MAX_FRAME];
        let mut plain = [0u8; MAX_FRAME];
        for attempt in 1..=SYNC_TRIES {
            // Every try is a new request, since the shield ignores repeated counters.
            let Some((request, n)) = self.seal(br#"{"get":"button"}"#, &mut frame) else {
                log::error!("No message counter available");
                return false;
            };
            while self.esp_now.receive().is_some() {}
            log::info!("Asking the shield for its actions ({attempt}/{SYNC_TRIES})");
            if let Err(e) = self
                .esp_now
                .send_async(&BROADCAST_ADDRESS, &frame[..n])
                .await
            {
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
                let Ok((reply, _)) = serde_json_core::from_slice::<Reply>(message) else {
                    log::info!("Ignored a frame from {}: not a reply", Mac(&shield));
                    continue;
                };
                if reply.to != me || reply.reply_to != request {
                    log::info!("Ignored a reply from {} to another request", Mac(&shield));
                    continue;
                }
                log::info!("Shield {} answered", Mac(&shield));
                let names = [
                    reply.single,
                    reply.double,
                    reply.triple,
                    reply.hold1,
                    reply.hold3,
                    reply.hold6,
                ];
                let mut stored = self.stored.clone();
                for (slot, name) in stored.actions.iter_mut().zip(names) {
                    *slot =
                        Name::try_from(name).unwrap_or_else(|_| Name::try_from("none").unwrap());
                }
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
                return true;
            }
        }
        log::warn!("The shield did not answer; is its hotspot on?");
        false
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
            Some(Event::Held(n)) => feedback(Feedback::Flashes(n)),
            Some(Event::LongHold) => {
                feedback(Feedback::Flashes(4));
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

#[embassy_executor::task]
async fn led_task(mut led: Output<'static>) {
    loop {
        match FEEDBACK.wait().await {
            Feedback::Flashes(n) => {
                for _ in 0..n {
                    led.set_low();
                    Timer::after(Duration::from_millis(100)).await;
                    led.set_high();
                    Timer::after(Duration::from_millis(150)).await;
                }
            }
            Feedback::Failed => {
                led.set_low();
                Timer::after(Duration::from_secs(1)).await;
                led.set_high();
            }
        }
        if !FEEDBACK.signaled() {
            LED_BUSY.store(false, Ordering::Relaxed);
        }
    }
}
