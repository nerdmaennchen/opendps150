//! Minimal SCPI command parser for the DPS-150.
//!
//! Supported (case-insensitive, short or long form, `[]` = optional node):
//!
//! | command                         | meaning                                   |
//! |---------------------------------|-------------------------------------------|
//! | `*IDN?`                         | identification                            |
//! | `*RST`                          | output off                                |
//! | `[SOURce:]VOLTage <V>` / `?`    | voltage setpoint                          |
//! | `[SOURce:]CURRent <A>` / `?`    | current setpoint (limit)                  |
//! | `OUTPut[:STATe] ON\|OFF\|1\|0` / `?` | output on/off                        |
//! | `OUTPut:MODE?`                  | `CV`, `CC` or `OFF`                       |
//! | `MEASure:VOLTage?`              | output voltage                            |
//! | `MEASure:CURRent?`              | output current                            |
//! | `MEASure:POWer?`                | output power                              |
//! | `MEASure:VOLTage:INPut?`        | input voltage                             |
//! | `MEASure:TEMPerature?`          | internal temperature                      |
//! | `MEASure:ALL?`                  | `Vout,Iout,Vin,Temp`                      |
//! | `MEASure:STREam ON\|OFF` / `?`  | binary stream of raw Vout/Iout samples    |
//! | `SYSTem:PD <9\|12\|15\|20>` / `?` | USB-PD input voltage request            |
//! | `SYSTem:ERRor?`                 | last error (`0,"No error"`)              |
//!
//! | `CALibration:VSET <seg>,<k>,<d>` / `? <seg>` | calibration (also VMEAS, ISET, IMEAS) |
//! | `CALibration:SAVE` / `:RESet`     | store to flash / back to stock calibration |
//! | `CALibration:SOURce?`             | `STOCK` or `USER`                         |
//! | `CALibration:VIN?`                | input level whose voltage calibration is active (9/12/15/20, 0 = base) |
//! | `CALibration:VIN:STORed?`         | levels with their own calibration (`12,20` or `NONE`) |
//! | `CALibration:VIN:CLEar`           | drop the per-level calibrations (RAM, until saved) |
//!
//! `CAL:VSET`/`CAL:VMEAS` act on the active level's calibration (created from the base on
//! first write) while the input is at a USB-PD level, else on the base calibration.
//! | `OUTPut:PERMission:KEY ON\|OFF` / `?` | RUN key may switch the output on       |
//! | `OUTPut:PERMission:USB:ON\|OFF ON\|OFF` / `?` | USB may switch on / off          |
//! | `SYSTem:SAVE`                     | store settings (and calibration) to flash |
//! | `SYSTem:BEEP <Hz>[,<ms>]`         | tone (default 100 ms; 0 Hz = stop)        |
//! | `SYSTem:BEEP:VOLume <0..100>` / `?` | buzzer volume                           |
//! | `SYSTem:BEEP:PLAY <rtttl>`        | melody, e.g. `d=8,o=5,b=140:c,e,g,4c6`    |
//! | `PROTection:OVP\|OCP\|OPP\|OTP\|LVP <x>` / `?` | protection limits (V, A, W, °C, input V) |
//! | `PRESet<n> <V>,<A>` / `?`         | preset n = 1..6 (query: `V,A`)            |
//! | `PRESet<n>:VOLTage <V>` / `?`     | preset voltage                            |
//! | `PRESet<n>:CURRent <A>` / `?`     | preset current                            |
//! | `PRESet<n>:LOAD`                  | preset -> setpoint (like `>` on the device) |
//!
//! | `SYSTem:BOOTloader`              | stock USB bootloader (USB drive for a firmware file); output must be off |
//! | `SYSTem:DEBug:READ? <addr>`      | 64 bytes of internal flash from `addr` (hex or decimal) as hex |
//!
//! Preset changes over SCPI are kept in RAM until `SYSTem:SAVE`.
//!
//! Several commands per line are separated by `;`.

/// Calibrated quantities (see `calib::Calibration`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CalItem {
    VSet,
    VMeas,
    ISet,
    IMeas,
}

/// Output switching permissions (see `config::OutputPolicy`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Perm {
    KeyOn,
    UsbOn,
    UsbOff,
}

use crate::limits::{LIMIT_ITEMS, LimitItem};
use crate::melody::{self, Melody};

/// One parsed command.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Command {
    Idn,
    Reset,
    SetVoltage(f32),
    GetVoltage,
    SetCurrent(f32),
    GetCurrent,
    SetOutput(bool),
    GetOutput,
    GetMode,
    MeasVoltage,
    MeasCurrent,
    MeasPower,
    MeasInputVoltage,
    MeasTemperature,
    MeasAll,
    SetStream(bool),
    GetStream,
    SetPd(u32),
    GetPd,
    GetError,
    /// `SYSTem:DEBug:SEQuence <n>`: switch-on sequence variant (experiments)
    SetOnSequence(u8),
    /// `SYSTem:DEBug:DITHer 0|1`: sigma-delta dithering of VSET/ISET on or off
    SetDither(bool),
    /// `SYSTem:DEBug:RAMP <V/s>`: downward slew limit of the voltage setpoint (0 = off)
    SetRamp(f32),
    /// `SYSTem:BOOTloader`: restart into the stock USB bootloader
    EnterBootloader,
    /// `SYSTem:DEBug:READ? <addr>`: `READ_LEN` bytes of internal flash (read only)
    ReadFlash(u32),
    SetCal(CalItem, u8, f32, f32),
    GetCal(CalItem, u8),
    CalSave,
    CalReset,
    GetCalSource,
    GetCalVin,
    GetCalVinStored,
    ClearCalVin,
    SetPerm(Perm, bool),
    GetPerm(Perm),
    Save,
    /// tone of `hz` (0 = stop) for `ms`
    Beep(u16, u16),
    SetBeepVolume(u8),
    GetBeepVolume,
    Play(Melody),
    /// preset (0-based) voltage and/or current
    SetPreset(u8, Option<f32>, Option<f32>),
    GetPreset(u8, PresetPart),
    LoadPreset(u8),
    SetLimit(LimitItem, f32),
    GetLimit(LimitItem),
}

/// Internal flash readable by `SYSTem:DEBug:READ?` (bootloader, firmware, settings).
pub const FLASH_START: u32 = 0x0800_0000;
pub const FLASH_END: u32 = 0x0804_0000;
/// Bytes per `SYSTem:DEBug:READ?` reply.
pub const READ_LEN: u32 = 64;

/// Unsigned integer, `0x` hex or decimal (exact, unlike `number`).
fn integer(arg: &str) -> Result<u32, Error> {
    let a = arg.trim();
    let r = match a.strip_prefix("0x").or_else(|| a.strip_prefix("0X")) {
        Some(h) => u32::from_str_radix(h, 16),
        None => a.parse(),
    };
    r.map_err(|_| Error::DataType)
}

/// What `PRESet<n>?` reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresetPart {
    Both,
    Voltage,
    Current,
}

/// SCPI error numbers (subset of the standard list).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// -113 Undefined header
    UndefinedHeader,
    /// -109 Missing parameter
    MissingParameter,
    /// -108 Parameter not allowed
    ParameterNotAllowed,
    /// -104 Data type error
    DataType,
    /// -222 Data out of range
    OutOfRange,
    /// -221 Settings conflict (e.g. saving while the output is on)
    SettingsConflict,
    /// -200 Execution error (e.g. flash write failed)
    Execution,
    /// -203 Command protected (output switching not permitted over USB)
    Protected,
    /// -114 Header suffix out of range (e.g. `PRESet7`)
    SuffixOutOfRange,
}

impl Error {
    pub fn code(self) -> i32 {
        match self {
            Error::UndefinedHeader => -113,
            Error::MissingParameter => -109,
            Error::ParameterNotAllowed => -108,
            Error::DataType => -104,
            Error::OutOfRange => -222,
            Error::SettingsConflict => -221,
            Error::Execution => -200,
            Error::Protected => -203,
            Error::SuffixOutOfRange => -114,
        }
    }

    pub fn message(self) -> &'static str {
        match self {
            Error::UndefinedHeader => "Undefined header",
            Error::MissingParameter => "Missing parameter",
            Error::ParameterNotAllowed => "Parameter not allowed",
            Error::DataType => "Data type error",
            Error::OutOfRange => "Data out of range",
            Error::SettingsConflict => "Settings conflict",
            Error::Execution => "Execution error",
            Error::Protected => "Command protected",
            Error::SuffixOutOfRange => "Header suffix out of range",
        }
    }
}

/// Splits a line into its `;`-separated commands.
pub fn split(line: &str) -> impl Iterator<Item = &str> {
    line.split(';').map(str::trim).filter(|s| !s.is_empty())
}

/// SCPI keyword match: `spec` is the long form with the short form in upper case
/// ("VOLTage"); accepts the short form or the full long form, case-insensitively.
fn kw(token: &str, spec: &str) -> bool {
    let short_len = spec.chars().take_while(|c| !c.is_ascii_lowercase()).count();
    let eq = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
    eq(token, &spec[..short_len]) || eq(token, spec)
}

/// Matches `nodes` against a pattern like `["[SOURce]", "VOLTage"]`.
fn path(nodes: &[&str], pattern: &[&str]) -> bool {
    fn go(nodes: &[&str], pattern: &[&str]) -> bool {
        match (nodes.first(), pattern.first()) {
            (None, None) => true,
            (_, Some(p)) if p.starts_with('[') => {
                let spec = &p[1..p.len() - 1];
                (nodes.first().is_some_and(|n| kw(n, spec)) && go(&nodes[1..], &pattern[1..]))
                    || go(nodes, &pattern[1..])
            }
            (Some(n), Some(p)) => kw(n, p) && go(&nodes[1..], &pattern[1..]),
            _ => false,
        }
    }
    go(nodes, pattern)
}

/// Keyword with a numeric suffix (`PRESet3`, `PRES3`): the number, if `token` matches.
fn kw_suffix(token: &str, spec: &str) -> Option<u32> {
    let split = token.find(|c: char| c.is_ascii_digit())?;
    let (word, digits) = token.split_at(split);
    if !kw(word, spec) || digits.len() > 3 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

fn volts(arg: &str) -> Result<f32, Error> {
    let v = number(arg)?;
    if (0.0..=crate::setpoint::V_MAX_MV as f32 / 1000.0).contains(&v) { Ok(v) } else { Err(Error::OutOfRange) }
}

fn amps(arg: &str) -> Result<f32, Error> {
    let a = number(arg)?;
    if (0.0..=crate::setpoint::I_MAX_MA as f32 / 1000.0).contains(&a) { Ok(a) } else { Err(Error::OutOfRange) }
}

fn number(arg: &str) -> Result<f32, Error> {
    let a = arg.trim();
    // tolerate unit suffixes "V", "A", "mV", "mA"
    let (num, scale) = if let Some(n) = a.strip_suffix("mV").or_else(|| a.strip_suffix("mA")) {
        (n, 0.001)
    } else if let Some(n) = a.strip_suffix('V').or_else(|| a.strip_suffix('A')) {
        (n, 1.0)
    } else {
        (a, 1.0)
    };
    num.trim().parse::<f32>().map(|v| v * scale).map_err(|_| Error::DataType)
}

fn boolean(arg: &str) -> Result<bool, Error> {
    let a = arg.trim();
    if a.eq_ignore_ascii_case("ON") || a == "1" {
        Ok(true)
    } else if a.eq_ignore_ascii_case("OFF") || a == "0" {
        Ok(false)
    } else {
        Err(Error::DataType)
    }
}

/// Parses one command (no `;`).
pub fn parse(cmd: &str) -> Result<Command, Error> {
    let cmd = cmd.trim();
    let (header, arg) = match cmd.find(|c: char| c.is_ascii_whitespace()) {
        Some(i) => (&cmd[..i], Some(cmd[i..].trim()).filter(|a| !a.is_empty())),
        None => (cmd, None),
    };
    let (header, query) = match header.strip_suffix('?') {
        Some(h) => (h, true),
        None => (header, false),
    };

    if header.starts_with('*') {
        return match (header.to_ascii_uppercase_fixed().as_str(), query, arg) {
            ("*IDN", true, None) => Ok(Command::Idn),
            ("*RST", false, None) => Ok(Command::Reset),
            (_, _, Some(_)) => Err(Error::ParameterNotAllowed),
            _ => Err(Error::UndefinedHeader),
        };
    }

    let mut buf: [&str; 4] = [""; 4];
    let mut n = 0;
    for node in header.trim_start_matches(':').split(':') {
        if n == buf.len() {
            return Err(Error::UndefinedHeader);
        }
        buf[n] = node;
        n += 1;
    }
    let nodes = &buf[..n];

    fn need_arg(a: Option<&str>) -> Result<&str, Error> {
        a.ok_or(Error::MissingParameter)
    }
    let no_arg = |c: Command| if arg.is_some() { Err(Error::ParameterNotAllowed) } else { Ok(c) };

    if let Some(n) = nodes.first().and_then(|t| kw_suffix(t, "PRESet")) {
        if !(1..=crate::setpoint::N_PRESETS as u32).contains(&n) {
            return Err(Error::SuffixOutOfRange);
        }
        let idx = (n - 1) as u8;
        let rest = &nodes[1..];
        return if rest.is_empty() {
            if query {
                no_arg(Command::GetPreset(idx, PresetPart::Both))
            } else {
                let mut it = need_arg(arg)?.split(',').map(str::trim);
                let v = volts(it.next().ok_or(Error::MissingParameter)?)?;
                let i = amps(it.next().ok_or(Error::MissingParameter)?)?;
                if it.next().is_some() {
                    return Err(Error::ParameterNotAllowed);
                }
                Ok(Command::SetPreset(idx, Some(v), Some(i)))
            }
        } else if path(rest, &["VOLTage"]) {
            if query { no_arg(Command::GetPreset(idx, PresetPart::Voltage)) } else { Ok(Command::SetPreset(idx, Some(volts(need_arg(arg)?)?), None)) }
        } else if path(rest, &["CURRent"]) {
            if query { no_arg(Command::GetPreset(idx, PresetPart::Current)) } else { Ok(Command::SetPreset(idx, None, Some(amps(need_arg(arg)?)?))) }
        } else if path(rest, &["LOAD"]) && !query {
            no_arg(Command::LoadPreset(idx))
        } else {
            Err(Error::UndefinedHeader)
        };
    }
    for item in LIMIT_ITEMS {
        let name = match item {
            LimitItem::Ovp => "OVP",
            LimitItem::Ocp => "OCP",
            LimitItem::Opp => "OPP",
            LimitItem::Otp => "OTP",
            LimitItem::Lvp => "LVP",
        };
        if path(nodes, &["PROTection", name]) {
            if query {
                return no_arg(Command::GetLimit(item));
            }
            let v = number(need_arg(arg)?)?;
            let f = item.format();
            let max = f.max as f32 / 10u32.pow(f.frac as u32) as f32;
            return if (0.0..=max).contains(&v) { Ok(Command::SetLimit(item, v)) } else { Err(Error::OutOfRange) };
        }
    }
    if path(nodes, &["[SOURce]", "VOLTage", "[LEVel]"]) {
        return if query { no_arg(Command::GetVoltage) } else { Ok(Command::SetVoltage(number(need_arg(arg)?)?)) };
    }
    if path(nodes, &["[SOURce]", "CURRent", "[LEVel]"]) {
        return if query { no_arg(Command::GetCurrent) } else { Ok(Command::SetCurrent(number(need_arg(arg)?)?)) };
    }
    if path(nodes, &["SYSTem", "BEEPer"]) && !query {
        let a = need_arg(arg)?;
        let mut it = a.split(',').map(str::trim);
        let hz = number(it.next().ok_or(Error::MissingParameter)?)?;
        let ms = match it.next() {
            Some(x) => number(x)?,
            None => 100.0,
        };
        if it.next().is_some() {
            return Err(Error::ParameterNotAllowed);
        }
        if !(hz == 0.0 || (50.0..=20000.0).contains(&hz)) || !(1.0..=10000.0).contains(&ms) {
            return Err(Error::OutOfRange);
        }
        return Ok(Command::Beep(hz as u16, ms as u16));
    }
    if path(nodes, &["SYSTem", "BEEPer", "VOLume"]) {
        if query {
            return no_arg(Command::GetBeepVolume);
        }
        let v = number(need_arg(arg)?)?;
        return if (0.0..=100.0).contains(&v) { Ok(Command::SetBeepVolume(v as u8)) } else { Err(Error::OutOfRange) };
    }
    if path(nodes, &["SYSTem", "BEEPer", "PLAY"]) && !query {
        return melody::parse(need_arg(arg)?).map(Command::Play).map_err(|e| match e {
            melody::MelodyError::TooLong => Error::OutOfRange,
            melody::MelodyError::Syntax => Error::DataType,
        });
    }
    for (item, name) in [(CalItem::VSet, "VSET"), (CalItem::VMeas, "VMEAS"), (CalItem::ISet, "ISET"), (CalItem::IMeas, "IMEAS")] {
        if path(nodes, &["CALibration", name]) {
            let a = need_arg(arg)?;
            let mut it = a.split(',').map(str::trim);
            let seg = number(it.next().ok_or(Error::MissingParameter)?)?;
            if !(0.0..=2.0).contains(&seg) || seg != (seg as u8) as f32 {
                return Err(Error::OutOfRange);
            }
            if query {
                return if it.next().is_some() { Err(Error::ParameterNotAllowed) } else { Ok(Command::GetCal(item, seg as u8)) };
            }
            let k = number(it.next().ok_or(Error::MissingParameter)?)?;
            let d = number(it.next().ok_or(Error::MissingParameter)?)?;
            if it.next().is_some() {
                return Err(Error::ParameterNotAllowed);
            }
            return Ok(Command::SetCal(item, seg as u8, k, d));
        }
    }
    for (perm, p) in [
        (Perm::KeyOn, &["OUTPut", "PERMission", "KEY"][..]),
        (Perm::UsbOn, &["OUTPut", "PERMission", "USB", "ON"][..]),
        (Perm::UsbOff, &["OUTPut", "PERMission", "USB", "OFF"][..]),
    ] {
        if path(nodes, p) {
            return if query { no_arg(Command::GetPerm(perm)) } else { Ok(Command::SetPerm(perm, boolean(need_arg(arg)?)?)) };
        }
    }
    if path(nodes, &["SYSTem", "BOOTloader"]) && !query {
        return no_arg(Command::EnterBootloader);
    }
    if path(nodes, &["SYSTem", "SAVE"]) && !query {
        return no_arg(Command::Save);
    }
    if path(nodes, &["CALibration", "SAVE"]) && !query {
        return no_arg(Command::CalSave);
    }
    if path(nodes, &["CALibration", "RESet"]) && !query {
        return no_arg(Command::CalReset);
    }
    if path(nodes, &["CALibration", "VIN"]) && query {
        return no_arg(Command::GetCalVin);
    }
    if path(nodes, &["CALibration", "VIN", "STORed"]) && query {
        return no_arg(Command::GetCalVinStored);
    }
    if path(nodes, &["CALibration", "VIN", "CLEar"]) && !query {
        return no_arg(Command::ClearCalVin);
    }
    if path(nodes, &["CALibration", "SOURce"]) && query {
        return no_arg(Command::GetCalSource);
    }
    if path(nodes, &["MEASure", "STREam"]) {
        return if query { no_arg(Command::GetStream) } else { Ok(Command::SetStream(boolean(need_arg(arg)?)?)) };
    }
    if path(nodes, &["OUTPut", "MODE"]) && query {
        return no_arg(Command::GetMode);
    }
    if path(nodes, &["OUTPut", "[STATe]"]) {
        return if query { no_arg(Command::GetOutput) } else { Ok(Command::SetOutput(boolean(need_arg(arg)?)?)) };
    }
    if path(nodes, &["SYSTem", "DEBug", "READ"]) && query {
        let a = integer(need_arg(arg)?)?;
        return if a >= FLASH_START && a.checked_add(READ_LEN).is_some_and(|e| e <= FLASH_END) {
            Ok(Command::ReadFlash(a))
        } else {
            Err(Error::OutOfRange)
        };
    }
    if query {
        let m = |p: &[&str]| path(nodes, p);
        let c = if m(&["MEASure", "VOLTage", "INPut"]) {
            Command::MeasInputVoltage
        } else if m(&["MEASure", "[SCALar]", "VOLTage", "[DC]"]) {
            Command::MeasVoltage
        } else if m(&["MEASure", "[SCALar]", "CURRent", "[DC]"]) {
            Command::MeasCurrent
        } else if m(&["MEASure", "[SCALar]", "POWer", "[DC]"]) {
            Command::MeasPower
        } else if m(&["MEASure", "TEMPerature"]) {
            Command::MeasTemperature
        } else if m(&["MEASure", "ALL"]) {
            Command::MeasAll
        } else if m(&["SYSTem", "ERRor", "[NEXT]"]) {
            Command::GetError
        } else if m(&["SYSTem", "PD"]) {
            Command::GetPd
        } else {
            return Err(Error::UndefinedHeader);
        };
        return no_arg(c);
    }
    if path(nodes, &["SYSTem", "DEBug", "DITHer"]) {
        return Ok(Command::SetDither(boolean(need_arg(arg)?)?));
    }
    if path(nodes, &["SYSTem", "DEBug", "RAMP"]) {
        let v = number(need_arg(arg)?)?;
        return if (0.0..=100000.0).contains(&v) { Ok(Command::SetRamp(v)) } else { Err(Error::OutOfRange) };
    }
    if path(nodes, &["SYSTem", "DEBug", "SEQuence"]) {
        let v = number(need_arg(arg)?)?;
        return if (0.0..=3.0).contains(&v) { Ok(Command::SetOnSequence(v as u8)) } else { Err(Error::OutOfRange) };
    }
    if path(nodes, &["SYSTem", "PD"]) {
        let v = number(need_arg(arg)?)?;
        return match v as u32 {
            9 | 12 | 15 | 20 if v == (v as u32) as f32 => Ok(Command::SetPd(v as u32)),
            _ => Err(Error::OutOfRange),
        };
    }
    Err(Error::UndefinedHeader)
}

/// Small helper: ASCII upper case into a fixed buffer (no alloc).
trait UpperFixed {
    fn to_ascii_uppercase_fixed(&self) -> FixedStr;
}

struct FixedStr {
    buf: [u8; 8],
    len: usize,
}

impl FixedStr {
    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }
}

impl UpperFixed for str {
    fn to_ascii_uppercase_fixed(&self) -> FixedStr {
        let mut f = FixedStr { buf: [0; 8], len: 0 };
        for b in self.bytes().take(8) {
            f.buf[f.len] = b.to_ascii_uppercase();
            f.len += 1;
        }
        f
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits() {
        assert_eq!(parse("PROT:OVP 12.5"), Ok(Command::SetLimit(LimitItem::Ovp, 12.5)));
        assert_eq!(parse("protection:otp?"), Ok(Command::GetLimit(LimitItem::Otp)));
        assert_eq!(parse("PROT:OCP 500mA"), Ok(Command::SetLimit(LimitItem::Ocp, 0.5)));
        assert_eq!(parse("PROT:OPP 151"), Err(Error::OutOfRange));
        assert_eq!(parse("PROT:XYZ 1"), Err(Error::UndefinedHeader));
    }

    #[test]
    fn cal_vin() {
        assert_eq!(parse("CAL:VIN?"), Ok(Command::GetCalVin));
        assert_eq!(parse("CALIBRATION:VIN:STORED?"), Ok(Command::GetCalVinStored));
        assert_eq!(parse("CAL:VIN:CLE"), Ok(Command::ClearCalVin));
        assert_eq!(parse("CAL:VIN:CLE 1"), Err(Error::ParameterNotAllowed));
    }

    #[test]
    fn presets() {
        assert_eq!(parse("PRES1 12,2.5"), Ok(Command::SetPreset(0, Some(12.0), Some(2.5))));
        assert_eq!(parse("preset6?"), Ok(Command::GetPreset(5, PresetPart::Both)));
        assert_eq!(parse("PRESet3:VOLT 5V"), Ok(Command::SetPreset(2, Some(5.0), None)));
        assert_eq!(parse("PRES3:CURR 500mA"), Ok(Command::SetPreset(2, None, Some(0.5))));
        assert_eq!(parse("PRES3:CURR?"), Ok(Command::GetPreset(2, PresetPart::Current)));
        assert_eq!(parse("PRES2:VOLTAGE?"), Ok(Command::GetPreset(1, PresetPart::Voltage)));
        assert_eq!(parse("PRES4:LOAD"), Ok(Command::LoadPreset(3)));
        assert_eq!(parse("PRES7?"), Err(Error::SuffixOutOfRange));
        assert_eq!(parse("PRES0 1,1"), Err(Error::SuffixOutOfRange));
        assert_eq!(parse("PRES1 31,1"), Err(Error::OutOfRange));
        assert_eq!(parse("PRES1:CURR 5.2"), Err(Error::OutOfRange));
        assert_eq!(parse("PRES1 5"), Err(Error::MissingParameter));
        assert_eq!(parse("PRES1:LOAD 1"), Err(Error::ParameterNotAllowed));
        assert_eq!(parse("PRES1:FOO"), Err(Error::UndefinedHeader));
        assert_eq!(parse("PRES?"), Err(Error::UndefinedHeader));
    }

    #[test]
    fn common_commands() {
        assert_eq!(parse("*IDN?"), Ok(Command::Idn));
        assert_eq!(parse("*idn?"), Ok(Command::Idn));
        assert_eq!(parse("*RST"), Ok(Command::Reset));
        assert_eq!(parse("VOLT 3.3"), Ok(Command::SetVoltage(3.3)));
        assert_eq!(parse("SOUR:VOLT:LEV 12"), Ok(Command::SetVoltage(12.0)));
        assert_eq!(parse(":source:voltage 5V"), Ok(Command::SetVoltage(5.0)));
        assert_eq!(parse("CURR 500mA"), Ok(Command::SetCurrent(0.5)));
        assert_eq!(parse("curr?"), Ok(Command::GetCurrent));
        assert_eq!(parse("VOLTage?"), Ok(Command::GetVoltage));
        assert_eq!(parse("OUTP ON"), Ok(Command::SetOutput(true)));
        assert_eq!(parse("OUTPUT:STATE 0"), Ok(Command::SetOutput(false)));
        assert_eq!(parse("OUTP?"), Ok(Command::GetOutput));
        assert_eq!(parse("OUTP:MODE?"), Ok(Command::GetMode));
        assert_eq!(parse("MEAS:VOLT?"), Ok(Command::MeasVoltage));
        assert_eq!(parse("MEAS:SCAL:VOLT:DC?"), Ok(Command::MeasVoltage));
        assert_eq!(parse("MEAS:VOLT:INP?"), Ok(Command::MeasInputVoltage));
        assert_eq!(parse("MEAS:CURR?"), Ok(Command::MeasCurrent));
        assert_eq!(parse("MEAS:POW?"), Ok(Command::MeasPower));
        assert_eq!(parse("MEAS:TEMP?"), Ok(Command::MeasTemperature));
        assert_eq!(parse("MEAS:ALL?"), Ok(Command::MeasAll));
        assert_eq!(parse("MEAS:STRE ON"), Ok(Command::SetStream(true)));
        assert_eq!(parse("measure:stream off"), Ok(Command::SetStream(false)));
        assert_eq!(parse("MEAS:STREAM?"), Ok(Command::GetStream));
        assert_eq!(parse("SYST:PD 15"), Ok(Command::SetPd(15)));
        assert_eq!(parse("SYST:PD?"), Ok(Command::GetPd));
        assert_eq!(parse("SYST:ERR?"), Ok(Command::GetError));
        assert_eq!(parse("SYST:DEB:SEQ 2"), Ok(Command::SetOnSequence(2)));
        assert_eq!(parse("SYST:DEB:DITH 0"), Ok(Command::SetDither(false)));
        assert_eq!(parse("SYST:DEB:READ? 0x08000000"), Ok(Command::ReadFlash(0x0800_0000)));
        assert_eq!(parse("syst:debug:read? 134248448"), Ok(Command::ReadFlash(0x0800_7800)));
        assert_eq!(parse("SYST:DEB:READ? 0x0803FFC0"), Ok(Command::ReadFlash(0x0803_FFC0)));
        assert_eq!(parse("SYST:DEB:READ? 0x0803FFC1"), Err(Error::OutOfRange));
        assert_eq!(parse("SYST:DEB:READ? 0x20000000"), Err(Error::OutOfRange));
        assert_eq!(parse("SYST:DEB:READ? 0xZZ"), Err(Error::DataType));
        assert_eq!(parse("SYST:DEB:READ?"), Err(Error::MissingParameter));
        assert_eq!(parse("SYST:BOOT"), Ok(Command::EnterBootloader));
        assert_eq!(parse("system:bootloader"), Ok(Command::EnterBootloader));
        assert_eq!(parse("SYST:BOOT 1"), Err(Error::ParameterNotAllowed));
        assert_eq!(parse("SYST:BOOT?"), Err(Error::UndefinedHeader));
        assert_eq!(parse("CAL:VSET 0,555.727,-31.37"), Ok(Command::SetCal(CalItem::VSet, 0, 555.727, -31.37)));
        assert_eq!(parse("cal:imeas? 1"), Ok(Command::GetCal(CalItem::IMeas, 1)));
        assert_eq!(parse("CAL:SAVE"), Ok(Command::CalSave));
        assert_eq!(parse("SYST:BEEP 2000,50"), Ok(Command::Beep(2000, 50)));
        assert_eq!(parse("syst:beep 440"), Ok(Command::Beep(440, 100)));
        assert_eq!(parse("SYST:BEEP 10"), Err(Error::OutOfRange));
        assert_eq!(parse("SYST:BEEP:VOL 30"), Ok(Command::SetBeepVolume(30)));
        assert_eq!(parse("SYST:BEEP:VOL?"), Ok(Command::GetBeepVolume));
        assert!(matches!(parse("SYST:BEEP:PLAY d=8,o=5,b=140:c,e,g"), Ok(Command::Play(m)) if m.len == 3));
        assert_eq!(parse("SYST:BEEP:PLAY zz"), Err(Error::DataType));
        assert_eq!(parse("OUTP:PERM:KEY OFF"), Ok(Command::SetPerm(Perm::KeyOn, false)));
        assert_eq!(parse("OUTP:PERM:USB:ON?"), Ok(Command::GetPerm(Perm::UsbOn)));
        assert_eq!(parse("output:permission:usb:off 1"), Ok(Command::SetPerm(Perm::UsbOff, true)));
        assert_eq!(parse("SYST:SAVE"), Ok(Command::Save));
        assert_eq!(parse("CAL:RES"), Ok(Command::CalReset));
        assert_eq!(parse("CAL:SOUR?"), Ok(Command::GetCalSource));
        assert_eq!(parse("CAL:VSET 3,1,2"), Err(Error::OutOfRange));
        assert_eq!(parse("CAL:VSET 0,1"), Err(Error::MissingParameter));
    }

    #[test]
    fn errors() {
        assert_eq!(parse("VOLT"), Err(Error::MissingParameter));
        assert_eq!(parse("VOLT abc"), Err(Error::DataType));
        assert_eq!(parse("VOLT? 3"), Err(Error::ParameterNotAllowed));
        assert_eq!(parse("VOLTA 3"), Err(Error::UndefinedHeader));
        assert_eq!(parse("OUTP maybe"), Err(Error::DataType));
        assert_eq!(parse("SYST:PD 10"), Err(Error::OutOfRange));
        assert_eq!(parse("FOO:BAR?"), Err(Error::UndefinedHeader));
        assert_eq!(parse("*IDN"), Err(Error::UndefinedHeader));
    }

    #[test]
    fn splitting() {
        let v: [&str; 3] = {
            let mut it = split("VOLT 1; CURR 0.1 ;OUTP ON;");
            [it.next().unwrap(), it.next().unwrap(), it.next().unwrap()]
        };
        assert_eq!(v, ["VOLT 1", "CURR 0.1", "OUTP ON"]);
    }
}
