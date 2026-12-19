# XIAO ESP32-C5 / ESP32-C6 Rust starter

Bare-metal (`no_std`) Rust firmware using [esp-hal](https://github.com/esp-rs/esp-hal)
1.3, the stable release when this starter was created. It blinks the onboard
user LED every half second: GPIO27 on the XIAO ESP32-C5 and GPIO15 on the
XIAO ESP32-C6. Both LEDs are active-low. There is no ESP-IDF, RTOS, allocator
or network stack in the application; the ESP-IDF second-stage bootloader is
flashed by espflash.

This is the Rust counterpart of the C++/ESP-IDF
[xiao-esp32-starter](https://github.com/jeroenflvr/xiao-esp32-starter) template.

<!-- template:start -->
## Create your project from this template

This repository is a GitHub template. Click **Use this template** >
**Create a new repository** on GitHub, or run
`gh repo create my-project --template jeroenflvr/xiao-esp32-rust-starter --clone`.
Then, in the new repository:

```text
task init
```

`task init` renames the Cargo package and binary (in `Cargo.toml`,
`Cargo.lock` and `Taskfile.yml`) and the README title to the folder name, with
characters other than letters, digits, `_` and `-` replaced by `_`. Pass a
name explicitly with `task init NAME=my_project`. It also removes this
section. The rename happens only once: it refuses a new `NAME` once the
package is no longer called `xiao-starter`. Review and commit the changes,
then continue with the prerequisites below.

<!-- template:end -->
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

The default board is ESP32-C6. Select the ESP32-C5 and, if necessary, a port:

```text
task build BOARD=esp32c5
task flash:monitor BOARD=esp32c5 PORT=COM3
task flash:monitor BOARD=esp32c6 PORT=/dev/ttyACM0
```

Port autodetection is used if `PORT` is omitted. To avoid passing `BOARD`
and `PORT` every time, save them as this checkout's defaults:

```text
task init BOARD=esp32c5 PORT=/dev/cu.usbmodem1101
```

They are stored in `.env`, which git ignores; rerun `task init` to change
them. Values passed on the command line still take precedence. Linux users may need serial
device permissions. Use a USB data cable; if flashing fails, hold BOOT while
pressing RESET, release BOOT, then retry. Exit the monitor with Ctrl+C.

`task --list` shows all commands. `task test` checks the init script.
`task check` runs `cargo fmt --check` and
clippy for both boards; `task clean` cleans the selected board's build.
Builds are isolated under `target/esp32c5` and `target/esp32c6`.

The board is selected with a Cargo feature (`esp32c5` or `esp32c6`); exactly
one must be enabled. To use Cargo directly:

```text
cargo build --release --features esp32c6 --target-dir target/esp32c6
```

Firmware is built with the `release` profile (`opt-level = "s"`, fat LTO).
espflash reads the flash size from the chip (8 MB on the C5, 4 MB on the C6).
This is a starting point, not a performance benchmark; measure and tune for
your application. Edit `src/main.rs` and `Cargo.toml` to add code and
dependencies; chip-specific crate features belong in the `[features]` table.
Many esp-hal drivers (for example `delay`, Wi-Fi via `esp-radio`, async via
`esp-rtos`/Embassy) require esp-hal's `unstable` feature. See the
[esp-hal examples](https://github.com/esp-rs/esp-hal/tree/main/examples) and
the [Rust on ESP book](https://docs.espressif.com/projects/rust/book/).

The C6 has an antenna switch that applications using Wi-Fi must configure:
GPIO3 low enables it; GPIO14 selects the onboard antenna when low or the
external antenna when high. Consult the board documentation for your hardware
before enabling the radio.

Board references: [C5](https://wiki.seeedstudio.com/xiao_esp32c5_getting_started/)
and [C6](https://wiki.seeedstudio.com/xiao_esp32c6_getting_started/).
