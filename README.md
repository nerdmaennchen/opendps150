# opendps150

Open replacement firmware for the **FNIRSI DPS-150** USB-C lab power supply, written in Rust.
It comes with `dps150`, a host tool with a command line, terminal UI, web UI and MCP server.

**➜ [Download and install](#installation)**: copy one file onto the device, no tools needed.

![Dashboard](docs/images/dashboard.png)

> **Read the [ground warning](#ground-the-current-limit-can-be-bypassed) before you rely
> on the current limit.** It applies to the stock firmware just as much: it comes from the
> hardware.

## Features

- **Output control** with the same keys as the stock firmware: 0–30 V, 0–5.1 A, 150 W. The
  setpoint is edited digit by digit, and changes apply while you turn the encoder.
  The setpoint is stored 2 s after the last change, also with the output on, and is
  restored at the next start.
- **Four display themes:**
  - Neon Cyan, Cyberpunk and LCARS: dashboard with V/I, power and log tabs, and a 60 s graph.
  - Classic: big numbers, in the look of the stock menu.
- **Presets P1–P6:** preview on the main screen, load with one key, edit in the settings or
  over USB.
- **Protections:** over voltage, over current, over power, over temperature and input under
  voltage. They can be set on the device and over USB. A protection trip sounds a
  selectable alarm.
- **Settings menu** modelled on the stock one. Pages: Power, Output, Sound, System and About.
- **USB (CDC serial) with SCPI commands:** setpoints, output, measurements, presets,
  protections, calibration, buzzer, and a binary stream of raw samples.
- **Calibration:**
  - Uses the stock calibration of your device; the stock calibration sector is never
    written.
  - Your own calibration is stored separately.
  - The voltage calibration can be set per USB-PD input level (9/12/15/20 V).
  - A guided calibration runs from the host tool.
- **Flicker-free UI:** only changed pixels are redrawn.
- **Host tool `dps150`:**
  - Controls any number of supplies.
  - Command line, terminal UI with mouse support, browser UI, and an MCP server for AI
    assistants.
  - Calibration helper (see [`dps-host/README.md`](dps-host/README.md)).

| | |
|---|---|
| ![Dashboard, Neon Cyan](docs/images/dashboard.png) | ![Dashboard, Cyberpunk](docs/images/neon.png) |
| Neon Cyan, V/I tab | Cyberpunk |
| ![Dashboard, LCARS](docs/images/lcars.png) | ![Log tab](docs/images/dashboard_log.png) |
| LCARS | Log tab (Ah, Wh, on-time, temperature) |
| ![Classic](docs/images/classic.png) | ![Classic, preset mode](docs/images/classic_preset.png) |
| Classic | Classic, choosing preset P3 |

## Operation

### Main screen

| Key | Function |
|---|---|
| Encoder | changes the selected digit (applies immediately) |
| `<` `>` | moves the digit cursor |
| `⇆` | cycles voltage → current → preset |
| RUN (side) | output on/off; switching off is always possible |
| M | dashboard: next tab (V/I → P → LOG); classic: diagnostics screen |
| HOME | settings |

**Presets:** press `⇆` until the setpoint row shows `P1`. The encoder then picks a preset
(preview only), and `>` loads it. Turning the encoder does *not* load the preset. Otherwise
the output would briefly see every preset in between.

### Settings

| | |
|---|---|
| ![Power](docs/images/settings_power.png) | ![Output](docs/images/settings_output.png) |
| ![Sound](docs/images/settings_sound.png) | ![System](docs/images/settings_system.png) |

- **Navigation:** the encoder moves between rows; above the first row it moves onto the tab
  bar. `<` `>` `⇆` change a value (or the page, on the tab bar), and M goes to the next page.
  **HOME saves and returns.** If the output is on, the settings are saved once it is
  switched off: the CPU stalls while the flash is erased.
- **Power:**
  - Protection limits: OVP, OCP, OPP, OTP, LVP.
  - Editing: `⇆` starts and confirms, the encoder sets the digit, `<` `>` moves to another
    digit, M cancels.
- **Output:**
  - May the RUN key switch the output on? May USB switch it on or off?
  - USB ground notice.
  - Presets page.
- **Sound:**
  - Volume of tones and alarms.
  - Key click.
  - Alarm tone (5 choices) and alarm volume.
- **System:** display theme, brightness (14 levels), auto off, diagnostics screen (keys,
  encoder, ADC pins; `<` `>` change the USB-PD request).
  - **Auto off:** after this time with the output off and no key, encoder or SCPI
    activity, the display and backlight switch off (never, 1 to 60 min, default 5 min).
    Any key or encoder turn wakes it; that first press does nothing else. Switching the
    output on over USB wakes it as well. USB/SCPI keeps working while it is dark.
- **About:** firmware version, serial number, active calibration, input voltage.

![Diagnostics](docs/images/diagnostics.png)

![Presets](docs/images/presets.png)

**Presets page:**

| Key | Function |
|---|---|
| Encoder | selects a preset |
| `⇆` | cycles select → edit V → edit I |
| `<` `>` | moves the digit cursor |
| M | copies the current output setpoint into the selected preset |

## Installation

1. Download `APP_DPS-150_OPEN.bin` from the
   [latest release](https://github.com/nerdmaennchen/opendps150/releases/latest).
2. Unplug the device completely (power and USB).
3. **Hold HOME** and plug in the power supply.
4. Connect the micro-USB port to your computer. The device shows up as a USB drive.
5. Copy `APP_DPS-150_OPEN.bin` onto that drive with your file manager.
6. Unplug the device and plug it back in. It starts with the new firmware.

**Updating a running opendps150:** `dps150 update` (see [dps-host](dps-host/README.md))
or the web UI's update buttons do all of this. By hand: instead of steps 2 and 3, send
`SYSTem:BOOTloader` over USB/SCPI with the output off. The device restarts into the USB drive mode. This works only
with the stock bootloader this was developed against; with any other one the command answers
with an error and does nothing.

Your calibration stays in place: the firmware uses the factory calibration of your device
and never overwrites it.

**Going back:** the stock USB bootloader stays on the device, so you can always install
another firmware the same way. [Joy-it](https://joy-it.net/products/JT-PSM01) sells the
same supply as **JT-PSM01** and publishes its firmware (`APP_JT-PSM01_V1.0.1_260709.bin`).
It is functionally identical to the FNIRSI firmware (adds German instead of Chinese, and
reports itself as "JT-PSM01" over USB), so it is an easy way back to a stock firmware.

## USB / SCPI

The device enumerates as a CDC serial port (VID:PID `1209:0001`, the pid.codes test ID).
Commands follow SCPI and end with a newline. Several commands can share one line,
separated by `;`.

```text
*IDN?
VOLT 5;CURR 0.5;OUTP ON
MEAS:ALL?                 -> Vout,Iout,Vin,Temp
PROT:OVP 12               (also OCP, OPP, OTP, LVP)
PRES3 3.3,0.1 / PRES3:LOAD
SYST:PD 20                USB-PD input request (9/12/15/20)
SYST:SAVE                 store setpoint, presets and settings
SYST:ERR?
```

The full list is in [`dps-core/src/scpi.rs`](dps-core/src/scpi.rs). Most users will prefer
the host tool:

```sh
cargo install --path dps-host
dps150 status
dps150 set -u 5 -i 0.5 --on
dps150 tui
```

## Ground: the current limit can be bypassed

This is a property of the DPS-150 hardware and applies to the stock firmware as well.

The output switch and both current shunts (0.5 mΩ + 10 mΩ) sit in the **negative** output
path, between V− and the internal ground. The internal ground is also the ground of the
micro-USB data port, and so of the PC it is connected to.

```text
  V+ ──────────────────────────────────── DUT +
  V− ── FET ── shunts ── internal GND ─┬── DUT −     intended return path
                                       │
                       micro-USB GND ──┴── PC ─ ─ ─ other path ─ ─ ─ DUT −
```

**If the device under test is connected to that ground by another path**, part of the
return current flows through that path *around the shunts*. Typical other paths:

- the device under test hangs on the same PC by USB;
- a mains-earthed oscilloscope or logic analyser shares the PC's ground;
- a second power supply shares the input ground (see below).

The current limit (CC), the over-current protection and the current reading then see only
their share. The current splits like the resistances: shunts + FET ≈ 15 mΩ against the
outside path.

Measured:

- With a short wire from V− to the USB shield (≈ 25 mΩ), the supply showed and held 1.000 A
  while **1.6 A** flowed.
- Through ordinary USB cables (≈ 0.1–0.2 Ω), roughly **7–15 %** of the current bypasses
  the shunts.
- The firmware cannot detect this.

**What to do:**

- **Use a USB isolator** in the data cable (any full-speed isolator works), or
  disconnect USB while working.
- **Isolate the supply input too:** a normal mains USB-C charger is isolated. A USB-C PD
  port of the same PC is not, and neither is any source whose negative is tied to the PC
  ground.
- **Two DPS-150s for two rails:** give each one **its own charger**. Multi-port chargers
  almost always share the ground between their ports. Then both negative outputs, joined
  at your board, form exactly such a bypass, and each supply measures part of the other's
  current.
- **Check your setup:** both supplies powered, outputs off, USB disconnected. Measure
  between the two V− terminals: it must not be a low resistance. With USB connected
  through an isolator, a short from V− to the PC ground must not raise the current above
  the set limit.

The firmware shows a short notice ("USB ground: CC unsafe", tile "USB") with a double beep
when the output is switched on while a computer is connected to the data port. Turn it off
in Settings → Output → "USB ground notice".

![USB ground notice](docs/images/usb_notice.png)

With the output **off**, V− is disconnected and V+ is pulled to ground through ≈ 10 Ω
(output discharge). A device under test with its own supply is therefore loaded on its
supply rail.

## Other safety notes

- This drives a 150 W power stage. Keep the output unloaded while experimenting with the
  firmware.
- Never erase the last flash sector (`0x0803F800–0x0803FFFF`). It holds your device's
  factory calibration and the bootloader's start flag: if `0x0803FC00` is not `0x00`, the
  bootloader stays in USB-drive mode.
- During calibration only a voltmeter may be connected to the output.

## Hardware notes

| | |
|---|---|
| MCU | Artery AT32F415CCT7 (Cortex-M4 **without FPU**, 256 KB flash, 32 KB RAM, markings removed) |
| Display | ST7789, 320×240, SPI1 |
| Setpoints | VSET/ISET as PWM (TMR9, 7.2 kHz) into RC filters, with sigma-delta dithering for finer steps |
| USB-PD | CH224K in level mode (9/12/15/20 V) |
| Buzzer | passive, PB9 (TMR11), volume via duty cycle |

| Flash range | Use |
|---|---|
| `0x08000000–0x080077FF` | stock bootloader (USB drive), never touched |
| `0x08007800–0x0803EFFF` | this firmware |
| `0x0803F000–0x0803F7FF` | this firmware's settings and calibration |
| `0x0803F800–0x0803FFFF` | stock settings and factory calibration, never written |

## Development

### Build

```sh
rustup show                       # installs the pinned toolchain (rust-toolchain.toml)
cargo fw --features power         # firmware, release build
arm-none-eabi-objcopy -O binary target/thumbv7em-none-eabi/release/dps-fw APP_DPS-150_OPEN.bin
python3 tools/check_image.py APP_DPS-150_OPEN.bin
```

Without `--features power` the firmware builds without the power stage driver. The output
then cannot be switched on at all, which is handy for UI work. No hardware is needed for
UI work either: `cargo sim target/sim` renders all screens into PPM files.

### Flash via SWD

![SWD header](docs/images/swd_header.png)

The SWD header (P2: VDD, CLK, DIO, GND) and a UART header (P3) are next to the MCU.

```sh
tools/flash.sh APP_DPS-150_OPEN.bin    # OpenOCD + CMSIS-DAP probe (e.g. Raspberry Pi Debug Probe)
probe-rs attach --chip AT32F415CCT7 target/thumbv7em-none-eabi/release/dps-fw   # defmt log
```

`flash.sh`:

- erases only the sectors of the image and switches the output stage off before touching
  the flash;
- never touches the bootloader or the calibration sector.

`probe-rs run` cannot reset and halt this chip without an nRST line, so flashing goes
through OpenOCD.

With a probe's UART wire connected, the device is back-fed and the USB bootloader does not
start: remove that wire before using the bootloader.

### Notes

- The stock bootloader writes the copied file to `0x08007800`, the address this firmware is
  linked for, and only erases the sectors the image covers.
- At start the firmware reads the stock calibration from the last flash sector. If none is
  found, the output stays locked ("No calibration found!").
- Power the device from the USB-PD charger first, then connect the micro-USB data cable.
  With the PC connected first, some chargers only offer up to 12 V.

## Repository layout

| Path | Content |
|---|---|
| `dps-core` | hardware-independent logic: calibration, settings record, SCPI parser, setpoint editor, protections (host-testable, `cargo test`) |
| `dps-ui` | fonts, screens and widgets, drawn through a `Canvas` trait; `examples/sim.rs` renders them on the host |
| `dps-fw` | the firmware: clocks, board, ST7789, ADC, power stage, USB, buzzer, flash |
| `dps-host` | the `dps150` host tool |
| `tools` | `flash.sh`, image check, font generator (`genfonts.sh`, `mkfont.py`) |
| `fonts` | source fonts (SIL OFL 1.1, licenses alongside) |

`dps-core/testdata/stock_settings_page.bin` is the stock settings page of one device, used by
the tests as a format sample.

## License

Licensed under either of [Apache License 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT),
at your option. The fonts in `fonts/` and the bitmap fonts generated from them
(`dps-ui/src/fonts/`) are under the SIL Open Font License 1.1: Noto Sans, Noto Sans Mono,
Chakra Petch, Antonio.

This project is not affiliated with FNIRSI. It contains no FNIRSI code.
