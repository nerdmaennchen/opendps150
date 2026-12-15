# dps150 – host tool for the DPS-150 open firmware

One program to control any number of FNIRSI DPS-150 power supplies running the open
firmware over USB: command line, terminal UI, web UI and MCP server.

```sh
cargo install --path dps-host      # installs `dps150` into ~/.cargo/bin
```

> **Safety:** the DPS-150's USB data port shares its ground with the negative output path
> behind the current shunts. A device under test that is also grounded to the same PC (USB,
> scope, …) lets part of the current bypass the shunts, so the current limit and reading are
> too low (measured with a short wire: 1.6 A at a 1.000 A limit; through USB cables
> roughly 7–15 %). Use a USB isolator, see the main README.

## Command line

```sh
dps150 list                          # connected devices (index, alias, port, serial)
dps150 status [--json]               # setpoints, output, measurements of all devices
dps150 set -u 5 -i 0.5 --on          # 5 V, 0.5 A limit, output on
dps150 on | off
dps150 preset list | preset set 2 -u 3.3 -i 0.1 | preset load 2
dps150 save                          # setpoint + presets into the device flash (output off)
dps150 scpi "*IDN?" "MEAS:ALL?"      # raw SCPI
dps150 alias 1 bench                 # name a device (stored in ~/.config/dps150/aliases)
dps150 update --check                # installed firmware and the latest release
dps150 update                        # install the latest release from GitHub
dps150 update APP_DPS-150_OPEN.bin   # install an image file
```

`update` needs the output off. The device switches to its USB bootloader, the image is
copied onto the bootloader's drive (Linux: mounted with `udisksctl`), the bootloader
programs it and starts it again (about 15 s; calibration and settings stay). A device that
is already in bootloader mode (HOME held at power-on, e.g. still with the stock firmware)
is written with `dps150 update --drive [MOUNT_POINT]`. The web UI has the same on every
device card ("Update from file…", "Update to …").

With several devices, choose with `-d/--device`: alias, serial number (or a unique suffix
of at least 4 characters), port, index from `dps150 list`, `all`, or a comma separated
list: `dps150 -d all off`, `dps150 -d bench,2 set -u 12`. `DPS150_DEVICE` sets a default.

## Calibration

The output voltage (setpoint and reading) is calibrated separately for each USB-PD input
level, because the internal 3.3 V reference shifts a little with the input voltage. Only
a voltmeter may be connected to the output during calibration.

### With an AI assistant (recommended for automatic calibration)

`dps150 mcp` offers the tools `calibration_begin`, `calibration_point`,
`calibration_reference`, `calibration_apply` and `calibration_end`. Give an assistant
(e.g. Claude Code) access to these and to your multimeter (its MCP server, or a command
line tool it may run), connect only the meter to the output and ask, for example:

> Calibrate the output voltage of my DPS-150 at all USB-PD levels. Read the reference
> voltage from my multimeter, verify the result and save it.

The assistant switches the input levels, sets the points, reads the meter, uploads the
fitted lines, checks them and finally stores them.

### On the command line

```sh
dps150 calibrate                              # type the meter readings in (2 points/segment)
dps150 calibrate --pd 12,20 --save            # only these levels, store without asking
dps150 calibrate -m 'cmd:my-meter --read'     # a command that prints the voltage (5 points/segment, verified)
```

Per level the tool requests the PD voltage, measures 3 segments (< 5 V, < 15 V, >= 15 V, up
to input - 1.5 V), fits new lines, uploads them with `CAL:VSET`/`CAL:VMEAS` (stored by the
firmware for that input level), optionally verifies, and finally asks whether to save.
Ctrl+C switches the output off and restores setpoint and PD request.

## Interactive

- `dps150 tui` – table of all devices; big output voltage/current (5 lines high when the
  terminal is large enough), buttons and trend of the selected one.
  Keys: ↑↓ select, Space output on/off, `x` all outputs off, `v`/`c` enter voltage/current,
  `1`-`6` load preset, `s` save, `q` quit. Mouse: click a row to select, wheel over the
  table, click the buttons (OUTPUT, V, A, P1–P6, SAVE, ALL OFF in the title bar).
- `dps150 web [--listen 127.0.0.1:8150]` – browser UI (one card per device) and a JSON API
  (see `src/web.rs`). There is no login: only listen on other addresses than localhost in a
  trusted network.
- `dps150 tui --web 127.0.0.1:8150` – both at once.

A serial port can only be opened by one program. While `web` (or `tui --web`) runs, the
other tools reach the devices through it: `dps150 --remote http://127.0.0.1:8150 status`
(or `DPS150_REMOTE=...`).

## MCP server

`dps150 mcp` speaks MCP over stdin/stdout. Tools: `list_devices`, `get_status`,
`set_output`, `set_setpoint`, `get_presets`, `set_preset`, `load_preset`,
`save_settings`, `scpi` and the calibration tools above. For Claude Code:

```sh
claude mcp add dps150 -- dps150 mcp
# or, sharing the devices with a running web UI:
claude mcp add dps150 -- dps150 --remote http://127.0.0.1:8150 mcp
```
