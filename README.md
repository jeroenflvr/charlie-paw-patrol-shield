# charlie-paw-patrol-shield

Firmware for a Paw Patrol sheriff's shield badge: a XIAO ESP32-C6 drives a
chain of 17 WS2813 LEDs around the upside-down triangle shield: 5 on the top
edge and 6 on each side.
The shield joins your Wi-Fi and serves a control page where each edge (top,
left, right) gets its own pattern, color, brightness, speed and density. The control page is in
Dutch (Flemish); the code and documentation are in English. It is bare-metal
(`no_std`) Rust using [esp-hal](https://github.com/esp-rs/esp-hal) 1.3,
[esp-radio](https://crates.io/crates/esp-radio) and Embassy; there is no
ESP-IDF in the application.

## Hardware

The chain's data input (DI) is on D2 (GPIO2). It is one strip cut into a piece of
5 and two of 6, joined with wires (5V, GND, DO→DI and BO→BI). Seen from the
front, the chain runs:

| LEDs  | Edge  | Direction |
|-------|-------|-----------|
| 0-4   | Top   | left to right |
| 5-10  | Right | top to the bottom tip |
| 11-16 | Left  | bottom tip to the top |

If a piece runs the other way or has another length, change `TOP_LEDS`,
`SIDE_LEDS` or the `wiring` table in `src/patterns.rs`. Both RMT transmit
channels' memory drives the one chain. The LEDs run directly off the LiPo; the default current limit is 1000 mA and
can be changed on the page (17 LEDs at full white draw roughly 850-950 mA).

A push button between D3 (GPIO21) and GND controls the shield without a phone;
the internal pull-up is used, so no resistor is needed.

The XIAO's own user LED (GPIO15) is on while the shield is connected to the
home Wi-Fi and off while the hotspot is running.

### Parts list

What the firmware expects:

| Qty | Part | Notes |
|-----|------|-------|
| 1 | Seeed Studio XIAO ESP32-C6 | Any other ESP32-C6 needs other pins in `src/main.rs` |
| 1 | 2.4 GHz antenna with U.FL (IPEX1) plug | Required: the firmware selects the external antenna (GPIO14 high); set GPIO14 low in `src/main.rs` to use the onboard antenna instead |
| 17 | WS2813 LEDs, 5 V, on one strip | Cut into pieces of 5 (top) and 6 + 6 (sides); WS2813 has the backup data line (BI/BO). Pick an LED density (e.g. 30 or 60 LEDs/m) that fits the edges of the shield |
| 1 | Single-cell LiPo, 3.7 V, with protection circuit | Feeds the LEDs and the XIAO. It must deliver at least 1.2 A continuously (17 LEDs at the 1000 mA default limit plus the XIAO's ~100 mA with Wi-Fi). 1000-2000 mAh is a practical size; at the full limit a 2000 mAh cell lasts about 1.5 hours, much longer with dimmer patterns |
| 1 | Momentary push button, normally open | Between D3 (GPIO21) and GND; no resistor (internal pull-up). A 6×6 mm tactile switch or a 12-16 mm panel-mount button |
| — | Wire | 22-24 AWG (silicone is easiest) for 5 V and GND between the LED pieces and to the battery; 26-28 AWG for data (DO→DI, BO→BI) and the button |

Recommended:

| Qty | Part | Notes |
|-----|------|-------|
| 1 | 330 Ω resistor | In series with the data line, close to the first LED's DI; protects the data input and damps ringing |
| 1 | 470-1000 µF electrolytic capacitor, ≥ 6.3 V | Across 5 V and GND at the first LED; smooths the inrush when patterns switch to bright |
| 1 | Slide or toggle switch, ≥ 2 A | In the battery's plus lead, to switch the shield off (the firmware does not sleep). Put it between the cell and everything else; the XIAO then only charges the cell while the switch is on |
| 1 | JST-PH 2.0 connector pair | Most small LiPos use it; makes the battery replaceable |
| — | Heat-shrink tubing, hot glue or double-sided tape | Insulating joints and fixing the strip and the XIAO to the shield |

Wiring: the LiPo goes to the XIAO's BAT+ and BAT− pads (on the back), and
from there with the thicker wire to 5 V and GND of the first LED piece; the
pieces are joined 5 V to 5 V, GND to GND, DO→DI and BO→BI. D2 goes (through
the resistor) to DI of the first LED; its BI goes to GND. The XIAO charges the
LiPo from USB-C. At a full LiPo (4.2 V) the LEDs see less than 5 V, which they
handle fine, and the XIAO's 3.3 V data signal is high enough for them.

## Configuration

Settings are read from `.env` when building (variables in the environment take
precedence) and baked into the firmware:

| Variable        | Default           | Meaning |
|-----------------|-------------------|---------|
| `WIFI_SSID`     | (none)            | Your Wi-Fi network |
| `WIFI_PASSWORD` | (none)            | Its password (empty for an open network) |
| `AP_SSID`       | `PawPatrolShield` | Name of the fallback access point |
| `AP_PASSWORD`   | (open)            | Its password, at least 8 characters |
| `HOSTNAME`      | `shield`          | The page is at `http://<HOSTNAME>.local/` |
| `ESPNOW_KEY`    | (off)             | 64 hex digits; enables [ESP-NOW](#esp-now) in hotspot mode |

Rebuild and flash after changing them.

## Using it

After `task flash:monitor` the serial log shows the page address, for example
`http://192.168.1.42/`; `http://shield.local/` works on most computers and
phones (mDNS). If the shield cannot reach your Wi-Fi for 30 seconds, it starts
the access point `PawPatrolShield`; join it and the page opens by itself
(captive portal) or browse to `http://192.168.4.1/`. The access point runs on
channel 1 and the shield is not connected to your Wi-Fi meanwhile. It stays on
until you hold the button for 10 seconds; then the shield connects to your
Wi-Fi again (and falls back to the access point if that fails for 30 seconds).

The page switches the LEDs on and off and controls the master brightness, the
current limit and whether all
edges act as one 17-LED ring (one set of settings, clockwise animations), or
each edge separately. Per edge: pattern, color, brightness, speed (1/8× to
8×) and density (the percentage of LEDs lit, evenly spread). Settings are
saved to flash a few seconds after the last change and restored at power-up.

Patterns: off, solid, firefighter (red/white strobes and a rotating red
beacon), police (left half red, right half blue strobes), down to up, Xmas (red, green
and gold circling with sparkles), rainbow, breathe, twinkle, comet, fire,
heartbeat, Paw team (the pups' colors wiping down the shield) and scanner.
Each pup also has a pattern in their two uniform colors: Chase (blue/yellow
police strobes), Marshall (red filling from the bottom to the top), Skye (pink jet with a purple
trail), Rubble (yellow construction lights over blue), Rocky (spinning green
recycling arrows), Zuma (rising water with an orange buoy), Everest (snow over
teal and purple), Tracker (jungle with fireflies), Rex (orange dinosaur
stomps), Liberty (golden scanner over purple) and Ryder (lighthouse sweep over
orange). Firefighter, police, Xmas, rainbow, fire, Paw team and the pup
patterns use their own colors; their API names are the lower-case pup names
(`chase`, `marshall`, ...).

### The button

Each gesture runs an action chosen on the page (card "Knop"): a single,
double or triple click, or holding for 1, 3 or 6 seconds (decided when you
release; the LEDs flash white once, twice and three times as each hold time is
reached). The actions are: nothing, the next or previous pattern in the cycle
list, LEDs on/off (keeping all settings), the next brightness step (32, 64,
128, 192, 255), toggling "all edges as one ring", or any specific pattern.
Patterns chosen with the button show on the whole shield. The page also picks
which patterns the next/previous actions cycle through.

The defaults: click for the next pattern, double click for the previous one,
triple click for Chase, hold 1 s for on/off, 3 s for the next brightness step
and 6 s does nothing. When double and triple clicks do nothing, a single click
acts immediately instead of waiting 0.4 s for more clicks.

Holding the button for 10 seconds (four white flashes) switches the hotspot on,
even while the shield is on your Wi-Fi; hold 10 seconds again to switch it off.
The shield remembers this: switched off and on again, it starts in the mode the
button left it in. A hotspot that started because your Wi-Fi was unreachable is
not remembered; after a restart the shield tries your Wi-Fi first.

### API

The page uses a small JSON API: `GET /api/state` returns the settings and
status, `POST /api/state` changes any subset of them, for example:

```text
curl -X POST http://shield.local/api/state \
  -d '{"link":false,"top":{"pattern":"chase"},"left":{"pattern":"police"},"right":{"pattern":"fire","speed":160}}'
```

Top-level fields are `on`, `brightness` (0-255), `power_limit_ma` (0-3000, 0
is no limit), `link` (when true, the `left` settings drive all edges),
`top`/`left`/`right` with `pattern`, `brightness`, `r`, `g`, `b`, `speed`
(0-255, 128 is normal) and `density` (1-100), and `button` with `cycle` (a list
of pattern names) and `single`, `double`, `triple`, `hold1`, `hold3` and
`hold6`, each `none`, `next`, `previous`, `on_off`, `brightness`, `link` or a
pattern name. Setting a pattern switches the LEDs on unless the request also
sends `"on":false`. `action` runs one of those actions as if the button did it,
after the other fields, for example `{"action":"next"}`.

### ESP-NOW

While the hotspot runs, the shield also takes the same JSON messages over
ESP-NOW from another ESP32, so no phone or network is needed. Messages are
encrypted and authenticated with ChaCha20-Poly1305 using `ESPNOW_KEY`; anything
else is ignored. Generate a key with `openssl rand -hex 32`, put the same key in
`.env` for the shield and the sender, and rebuild both. ESP-NOW stays off
without a key.

`examples/espnow_sender.rs` turns a second ESP32-C6 into a serial sender: run
`task sender:flash:monitor`, type a message such as
`{"left":{"pattern":"down_to_up"},"on":true}` (at most 227 bytes) and press
Enter. It broadcasts on channel 1, the hotspot's channel; the shield does not
connect to your Wi-Fi while the hotspot runs, so the channel never changes.

A frame is `[1][counter: 6 bytes, little-endian][ciphertext][16-byte tag]`; the
nonce is the sender's MAC address followed by the counter bytes, and the first 7
bytes are authenticated too. Every sender must increase its counter with each
message, also after a restart (the example keeps it in its NVS partition). The
shield remembers the last counter of the 8 most recent senders and rejects
older ones; it forgets them when it restarts, so a recorded frame could then be
replayed once per sender until that sender sends a new message.

A sender can also send `{"get":"button"}`; the shield then broadcasts
`{"to":"<sender MAC, 12 hex digits>","reply_to":<counter of the request>,"single":"next",...,"hold6":"none"}`
with its button actions, and to `{"get":"state"}` it broadcasts
`{"to":"...","reply_to":...,"state":"<hex>"}` with its settings as they are
saved to flash (`Settings::encode` in `src/state.rs`). Replies are sealed the same way with the shield's MAC
and a random counter; `to` and `reply_to` show the sender that the reply is
fresh and meant for it.

### Button remote

`remote/` is the firmware for a battery remote: a XIAO ESP32-C6 on a LiPo
with a push button between D2 (GPIO2) and GND (internal pull-up), an
external U.FL antenna (selected with GPIO14 high, like the shield) and two
WS2813 LEDs whose data input (DI) is on D3 (GPIO21); their BI goes to GND and they run off 3V3 (or the battery), as VBUS is dead on
battery. It recognizes the same gestures as the shield's button (the code in
`src/gestures.rs` is shared) and sends the action the shield has configured for
each one, so next, previous, on/off, brightness, link and patterns behave
exactly like the shield's own button. Hold times count from when the remote
wakes, so they feel slightly longer.

At power-on the remote asks the shield for its actions (`{"get":"button"}`)
and stores them, with the shield's MAC address, in its NVS partition; until it
has them it uses the shield's defaults. Hold 10 seconds to fetch them again
after changing them on the page. The shield must be in hotspot mode.

After each command (and after fetching the actions) the remote asks the shield
for its settings (`{"get":"state"}`) and plays the same pattern on its two LEDs
until it sleeps, rendered with the shield's `src/patterns.rs`: the first LED
shows the shield's left half, the second its right half. The LEDs also flash
white once, twice or three times as the hold times are reached (four times at
10 seconds), green once when a command arrived but the settings did not and
twice when the actions were fetched, and stay red for a second when that
failed. They are kept dim so that the 3V3 regulator can feed them.

Five seconds after the last use, the remote goes into deep sleep until the
button is pressed again. If it keeps waking on its own, add an external
pull-up (for example 100 kΩ from D2 to 3V3).

It uses the `ESPNOW_KEY` from the shield's `.env`. Flash it with
`task remote:flash:monitor` (optional `PORT=...`); `remote:build`,
`remote:flash`, `remote:monitor`, `remote:check` and `remote:clean` work like
the shield's tasks.

The code: `src/patterns.rs` renders the patterns, `src/leds.rs` drives the
LEDs with the RMT peripheral, `src/http.rs` and `src/index.html` are the web
server and page, `src/dns.rs` answers mDNS and captive-portal DNS, and
`src/storage.rs` keeps the settings in the NVS partition, `src/button.rs`
and `src/gestures.rs` handle the button, and `src/espnow.rs` and
`src/espnow_frame.rs` receive and decrypt ESP-NOW messages.

## Prerequisites

Install [Task](https://taskfile.dev/installation/), Python 3.10 or newer
(for `task init` and `task test`) and Rust 1.100 or newer via
[rustup](https://rustup.rs/). On Linux and macOS the Python command is
`python3`; on Windows it is `python`. Linux users may also need `libudev-dev`
and `pkg-config` to build espflash.

On Windows, these can be installed with
[winget](https://learn.microsoft.com/windows/package-manager/winget/) from
PowerShell; open a new shell afterwards so `PATH` changes take effect:

```powershell
winget install --id Task.Task --exact
winget install --id Python.Python.3.12 --exact
winget install --id Rustlang.Rustup --exact
```

rustup on Windows needs the Visual Studio C++ Build Tools to compile host
programs such as espflash and this project's `build.rs`; `rustup-init`
offers to install them. Windows 10 and 11 include the USB serial driver
used by both boards, which appear as `COM` ports.

```text
task setup
task build
task flash:monitor
```

The project uses your active Rust toolchain; it does not pin or install one.
`task setup` only adds the `riscv32imac-unknown-none-elf` target (used by
both chips) to that toolchain and installs
[espflash](https://github.com/esp-rs/espflash). No Espressif compiler fork or
ESP-IDF download is needed.

The firmware targets the XIAO ESP32-C6. Select a port if necessary:

```text
task flash:monitor PORT=/dev/ttyACM0
```

Port autodetection is used if `PORT` is omitted. To avoid passing `PORT`
every time, save it as this checkout's default:

```text
task init PORT=/dev/ttyACM0
```

They are stored in `.env`, which git ignores; rerun `task init` to change
them. Values passed on the command line still take precedence. Linux users may need serial
device permissions. Use a USB data cable; if flashing fails, hold BOOT while
pressing RESET, release BOOT, then retry. Exit the monitor with Ctrl+C.

`task --list` shows all commands. `task test` checks the init script.
`task check` runs `cargo fmt --check` and
clippy; `task clean` cleans the build under `target/esp32c6`. To use Cargo
directly:

```text
cargo build --release --features esp32c6 --target-dir target/esp32c6
```

Firmware is built with the `release` profile (`opt-level = "s"`, fat LTO).
espflash reads the flash size from the chip (4 MB on the C6). The firmware
enables the C6's RF switch (GPIO3 low) and selects the external U.FL antenna
(GPIO14 high), so an antenna must be connected; to use the onboard antenna
instead, set GPIO14 low in `src/main.rs`. See the
[esp-hal examples](https://github.com/esp-rs/esp-hal/tree/main/examples), the
[Rust on ESP book](https://docs.espressif.com/projects/rust/book/) and the
[board reference](https://wiki.seeedstudio.com/xiao_esp32c6_getting_started/).
