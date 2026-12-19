//! ESP-NOW remote for the shield, for a second ESP32-C6.
//!
//! Type a JSON message in the serial monitor (`task sender:flash:monitor`) and press Enter; it
//! is encrypted with `ESPNOW_KEY` and broadcast on the shield's hotspot channel. The messages
//! are the JSON bodies of `POST /api/state`, for example
//! `{"left":{"pattern":"down_to_up"},"on":true}`.
//!
//! The counter that protects against replays is kept in this board's NVS partition, reserved
//! in blocks so the flash is only written once every `COUNTER_BLOCK` messages.

#![no_std]
#![no_main]

#[path = "../src/espnow_frame.rs"]
#[allow(dead_code)]
mod espnow_frame;

use embassy_executor::Spawner;
use esp_backtrace as _;
use esp_bootloader_esp_idf::partitions::{
    self, DataPartitionSubType, PARTITION_TABLE_MAX_LEN, PartitionEntry, PartitionType,
};
use esp_hal::{
    clock::CpuClock,
    flash::Flash,
    timer::timg::TimerGroup,
    usb::usb_serial_jtag::{Config as UsbConfig, UsbSerialJtag},
};
use esp_radio::esp_now::BROADCAST_ADDRESS;
use esp_radio::wifi::{ControllerConfig, Interface, WifiController};

use crate::espnow_frame::{CHANNEL, MAX_COUNTER, MAX_FRAME, MAX_MESSAGE};

esp_bootloader_esp_idf::esp_app_desc!();

const KEY: Option<[u8; 32]> = espnow_frame::parse_key(env!("ESPNOW_KEY"));
const COUNTER_BLOCK: u64 = 1024;
const COUNTER_MAGIC: [u8; 4] = *b"PPSC";
const SECTOR_SIZE: u32 = 4096;

#[esp_hal::main]
async fn main(_spawner: Spawner) -> ! {
    esp_println::logger::init_logger(log::LevelFilter::Info);
    let peripherals = esp_hal::init(esp_hal::Config::default().with_cpu_clock(CpuClock::max()));
    esp_alloc::heap_allocator!(size: 64 * 1024);
    let timg0 = TimerGroup::new(peripherals.TIMG0);
    esp_rtos::start(timg0.timer0);

    let Some(key) = KEY else {
        panic!("Set ESPNOW_KEY in .env to the shield's key and rebuild");
    };
    let cipher = espnow_frame::cipher(&key);
    let mut counter = Counter::new(Flash::new(peripherals.FLASH, Default::default()).unwrap());

    let controller = WifiController::new(peripherals.WIFI, ControllerConfig::default()).unwrap();
    let mut esp_now = controller.esp_now();
    esp_now.set_channel(CHANNEL).unwrap();
    let mac = Interface::station().mac_address();

    let (mut rx, _tx) = UsbSerialJtag::new(
        peripherals.USB_DEVICE,
        peripherals.GPIO13,
        peripherals.GPIO12,
        UsbConfig::default(),
    )
    .unwrap()
    .into_async()
    .split();

    log::info!(r#"Type a message and press Enter, e.g. {{"on":true}}"#);
    let mut line = [0u8; MAX_MESSAGE];
    let mut len = 0usize;
    let mut overflow = false;
    let mut frame = [0u8; MAX_FRAME];
    loop {
        let mut byte = [0u8; 1];
        if rx.read_async(&mut byte).await.is_err() {
            continue;
        }
        match byte[0] {
            b'\r' | b'\n' => {}
            // Backspace and delete.
            8 | 127 => {
                len = len.saturating_sub(1);
                continue;
            }
            b => {
                if len < line.len() {
                    line[len] = b;
                    len += 1;
                } else {
                    overflow = true;
                }
                continue;
            }
        }
        let message = &line[..core::mem::take(&mut len)];
        if core::mem::take(&mut overflow) {
            log::warn!("Too long; at most {MAX_MESSAGE} bytes");
            continue;
        }
        if message.is_empty() {
            continue;
        }
        let Some(count) = counter.next() else {
            log::error!("Cannot store the message counter; not sending");
            continue;
        };
        let n = espnow_frame::seal(&cipher, &mac, count, message, &mut frame).unwrap();
        log::info!(
            "Sending #{count}: {}",
            core::str::from_utf8(message).unwrap_or("(not UTF-8)")
        );
        if let Err(e) = esp_now.send_async(&BROADCAST_ADDRESS, &frame[..n]).await {
            log::warn!("Sending failed: {e:?}");
        }
    }
}

/// The message counter; it never repeats, also across restarts.
struct Counter {
    flash: Flash<'static, esp_hal::Blocking>,
    partition: PartitionEntry,
    next: u64,
    reserved: u64,
}

impl Counter {
    fn new(mut flash: Flash<'static, esp_hal::Blocking>) -> Self {
        let mut buffer = [0u8; PARTITION_TABLE_MAX_LEN];
        let table = partitions::read_partition_table(&mut flash, &mut buffer).unwrap();
        let partition = table
            .find_partition(PartitionType::Data(DataPartitionSubType::Nvs))
            .ok()
            .flatten()
            .expect("no NVS partition for the message counter");
        let mut counter = Self {
            flash,
            partition,
            next: 1,
            reserved: 1,
        };
        let mut stored = [0u8; 12];
        if let Ok(mut region) = counter.partition.as_flash_region(&mut counter.flash)
            && region.read(0, &mut stored).is_ok()
            && stored[..4] == COUNTER_MAGIC
        {
            // Counters below the stored value may have been used before the restart.
            counter.next = u64::from_le_bytes(stored[4..].try_into().unwrap()).max(1);
            counter.reserved = counter.next;
        }
        counter
    }

    fn next(&mut self) -> Option<u64> {
        if self.next > MAX_COUNTER {
            return None;
        }
        if self.next >= self.reserved {
            let reserved = (self.next + COUNTER_BLOCK).min(MAX_COUNTER + 1);
            let mut bytes = [0u8; 12];
            bytes[..4].copy_from_slice(&COUNTER_MAGIC);
            bytes[4..].copy_from_slice(&reserved.to_le_bytes());
            let mut region = self.partition.as_flash_region(&mut self.flash).ok()?;
            region.erase(0, SECTOR_SIZE).ok()?;
            region.write(0, &bytes).ok()?;
            self.reserved = reserved;
        }
        let count = self.next;
        self.next += 1;
        Some(count)
    }
}
