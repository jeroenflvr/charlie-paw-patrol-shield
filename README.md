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

Rebuild and flash after changing them.

## Using it

After `task flash:monitor` the serial log shows the page address, for example
`http://192.168.1.42/`; `http://shield.local/` works on most computers and
phones (mDNS). If the shield cannot reach your Wi-Fi for 30 seconds, it starts
the access point `PawPatrolShield`; join it and the page opens by itself
(captive portal) or browse to `http://192.168.4.1/`. While nobody is connected
to the access point, the shield retries your Wi-Fi every minute and turns the
access point off once it is connected.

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
police strobes), Marshall (red/yellow blaze), Skye (pink jet with a purple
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
even while the shield is on your Wi-Fi; hold 10 seconds again, or restart, to
switch it off.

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
sends `"on":false`.

The code: `src/patterns.rs` renders the patterns, `src/leds.rs` drives the
LEDs with the RMT peripheral, `src/http.rs` and `src/index.html` are the web
server and page, `src/dns.rs` answers mDNS and captive-portal DNS, and
`src/storage.rs` keeps the settings in the NVS partition and `src/button.rs`
handles the button.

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
