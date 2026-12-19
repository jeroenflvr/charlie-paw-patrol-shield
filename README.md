# charlie-paw-patrol-shield

Firmware for a Paw Patrol sheriff's shield badge: a XIAO ESP32-C6 drives a
chain of 18 WS2813 LEDs, 6 on each edge of the upside-down triangle shield.
The shield joins your Wi-Fi and serves a control page where each edge (top,
left, right) gets its own pattern, color, brightness, speed and density. The control page is in
Dutch (Flemish); the code and documentation are in English. It is bare-metal
(`no_std`) Rust using [esp-hal](https://github.com/esp-rs/esp-hal) 1.3,
[esp-radio](https://crates.io/crates/esp-radio) and Embassy; there is no
ESP-IDF in the application.

## Hardware

The chain's data input (DI) is on D2 (GPIO2). It is one strip cut into three
pieces of 6, joined with wires (5V, GND, DO→DI and BO→BI). Seen from the
front, the chain runs:

| LEDs  | Edge  | Direction |
|-------|-------|-----------|
| 0-5   | Top   | left to right |
| 6-11  | Right | top to the bottom tip |
| 12-17 | Left  | bottom tip to the top |

If a piece runs the other way, change the `wiring` table in
`src/patterns.rs`. Both RMT transmit channels' memory drives the one chain.
The LEDs run directly off the LiPo; the default current limit is 1000 mA and
can be changed on the page (18 LEDs at full white draw roughly 900 mA-1 A).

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

The page controls the master brightness, the current limit and whether all
edges act as one 18-LED ring (one set of settings, clockwise animations), or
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

The page uses a small JSON API: `GET /api/state` returns the settings and
status, `POST /api/state` changes any subset of them, for example:

```text
curl -X POST http://shield.local/api/state \
  -d '{"link":false,"top":{"pattern":"chase"},"left":{"pattern":"police"},"right":{"pattern":"fire","speed":160}}'
```

Top-level fields are `brightness` (0-255), `power_limit_ma` (0-3000, 0 is no
limit), `link` (when true, the `left` settings drive all edges) and
`top`/`left`/`right` with `pattern`, `brightness`, `r`, `g`, `b`,
`speed` (0-255, 128 is normal) and `density` (1-100).

The code: `src/patterns.rs` renders the patterns, `src/leds.rs` drives the
LEDs with the RMT peripheral, `src/http.rs` and `src/index.html` are the web
server and page, `src/dns.rs` answers mDNS and captive-portal DNS, and
`src/storage.rs` keeps the settings in the NVS partition.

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
