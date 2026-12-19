//! The WS2813 LED chain, driven by the RMT peripheral.

use esp_hal::{
    Blocking,
    gpio::Level,
    rmt::{PulseCode, TxChannel},
};

use crate::patterns::{Frame, LEDS};

// At a 10 MHz tick rate: 0.4 µs high + 0.8 µs low for a 0, 0.8 µs high + 0.4 µs low for a 1.
const ZERO: PulseCode = PulseCode::new(Level::High, 4, Level::Low, 8);
const ONE: PulseCode = PulseCode::new(Level::High, 8, Level::Low, 4);

pub struct Strip {
    channel: TxChannel<'static, Blocking>,
}

impl Strip {
    pub fn new(channel: TxChannel<'static, Blocking>) -> Self {
        Self { channel }
    }

    /// Sends the colors in GRB order. The latch (reset) is the pause until the next frame.
    pub fn write(&mut self, pixels: &Frame) {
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
        // Interrupts (Wi-Fi) must not delay that, or the strip would see a premature latch.
        let result = critical_section::with(|_| self.channel.transmit(&codes));
        if let Err(e) = result {
            log::warn!("LED transmit failed: {e:?}");
        }
    }
}
