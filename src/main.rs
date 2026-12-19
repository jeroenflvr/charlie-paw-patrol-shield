#![no_std]
#![no_main]

use esp_backtrace as _;
use esp_hal::gpio::{Level, Output, OutputConfig};
use esp_hal::main;
use esp_hal::time::{Duration, Instant};

#[cfg(all(feature = "esp32c5", feature = "esp32c6"))]
compile_error!("Enable exactly one of the esp32c5 and esp32c6 features");
#[cfg(not(any(feature = "esp32c5", feature = "esp32c6")))]
compile_error!("This project supports ESP32-C5 and ESP32-C6 only; enable one of their features");

esp_bootloader_esp_idf::esp_app_desc!();

const HALF_PERIOD: Duration = Duration::from_millis(100);

fn wait(duration: Duration) {
    let start = Instant::now();
    while start.elapsed() < duration {}
}

#[main]
fn main() -> ! {
    let peripherals = esp_hal::init(esp_hal::Config::default());

    #[cfg(feature = "esp32c5")]
    let led_pin = peripherals.GPIO27;
    #[cfg(feature = "esp32c6")]
    let led_pin = peripherals.GPIO15;

    // The user LED is active-low: start with it off.
    let mut led = Output::new(led_pin, Level::High, OutputConfig::default());

    loop {
        led.set_low();
        wait(HALF_PERIOD);
        led.set_high();
        wait(HALF_PERIOD);
    }
}
