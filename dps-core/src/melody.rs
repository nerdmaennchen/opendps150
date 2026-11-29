//! Melodies in RTTTL notation ("ringtone text transfer language"), integer only.
//!
//! `[name:][d=<dur>,o=<oct>,b=<bpm>:]<notes>` with notes `[dur]<c|d|e|f|g|a|b|p>[#][.][oct][.]`,
//! separated by commas, e.g. `d=8,o=5,b=140:c,e,g,4c6`. `p` is a pause. Defaults: d=4, o=5,
//! b=120. Octaves 3..8 are accepted.

/// One tone (`hz == 0`: pause) of `ms` milliseconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Note {
    pub hz: u16,
    pub ms: u16,
}

/// Maximum number of notes of one melody.
pub const MAX_NOTES: usize = 64;

/// A parsed melody (fixed capacity, no allocator).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Melody {
    pub notes: [Note; MAX_NOTES],
    pub len: usize,
}

impl Melody {
    pub const fn new() -> Self {
        Self { notes: [Note { hz: 0, ms: 0 }; MAX_NOTES], len: 0 }
    }

    pub fn as_slice(&self) -> &[Note] {
        &self.notes[..self.len]
    }

    pub fn push(&mut self, n: Note) -> Result<(), MelodyError> {
        if self.len == MAX_NOTES {
            return Err(MelodyError::TooLong);
        }
        self.notes[self.len] = n;
        self.len += 1;
        Ok(())
    }
}

impl Default for Melody {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MelodyError {
    Syntax,
    TooLong,
}

/// Octave 4 in 1/100 Hz, C..B (equal temperament, A4 = 440 Hz).
const OCT4_CHZ: [u32; 12] = [26163, 27718, 29366, 31113, 32963, 34923, 36999, 39200, 41530, 44000, 46616, 49388];

/// Frequency in Hz of `semitone` (0 = C .. 11 = B) in `octave` (3..=8).
pub fn note_hz(semitone: u8, octave: u8) -> u16 {
    let c = OCT4_CHZ[semitone as usize % 12];
    let c = if octave >= 4 { c << (octave - 4) } else { c >> (4 - octave) };
    ((c + 50) / 100) as u16
}

fn num(s: &str) -> Result<u32, MelodyError> {
    if s.is_empty() || s.len() > 5 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err(MelodyError::Syntax);
    }
    s.parse().map_err(|_| MelodyError::Syntax)
}

/// Parses an RTTTL string; surrounding quotes are ignored.
pub fn parse(s: &str) -> Result<Melody, MelodyError> {
    let s = s.trim().trim_matches('"').trim();
    let mut parts = s.rsplitn(3, ':');
    let notes = parts.next().unwrap_or("");
    let defaults = parts.next().unwrap_or("");
    // the remaining part, if any, is the name - ignored
    let (mut d, mut o, mut b) = (4u32, 5u32, 120u32);
    for kv in defaults.split(',').map(str::trim).filter(|x| !x.is_empty()) {
        let (k, v) = kv.split_once('=').ok_or(MelodyError::Syntax)?;
        let v = num(v.trim())?;
        match k.trim() {
            "d" | "D" => d = v,
            "o" | "O" => o = v,
            "b" | "B" => b = v,
            _ => return Err(MelodyError::Syntax),
        }
    }
    if !matches!(d, 1 | 2 | 4 | 8 | 16 | 32) || !(3..=8).contains(&o) || !(10..=900).contains(&b) {
        return Err(MelodyError::Syntax);
    }
    let whole_ms = 240_000 / b;
    let mut m = Melody::new();
    for tok in notes.split(',').map(str::trim).filter(|x| !x.is_empty()) {
        let bytes = tok.as_bytes();
        let mut i = 0;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        let dur = if i > 0 { num(&tok[..i])? } else { d };
        if !matches!(dur, 1 | 2 | 4 | 8 | 16 | 32) {
            return Err(MelodyError::Syntax);
        }
        let letter = *bytes.get(i).ok_or(MelodyError::Syntax)?;
        i += 1;
        let semitone: Option<u8> = match letter.to_ascii_lowercase() {
            b'c' => Some(0),
            b'd' => Some(2),
            b'e' => Some(4),
            b'f' => Some(5),
            b'g' => Some(7),
            b'a' => Some(9),
            b'b' | b'h' => Some(11),
            b'p' => None,
            _ => return Err(MelodyError::Syntax),
        };
        let mut sharp = false;
        let mut dotted = false;
        let mut oct = o;
        while i < bytes.len() {
            match bytes[i] {
                b'#' => sharp = true,
                b'.' => dotted = true,
                c @ b'3'..=b'8' => oct = (c - b'0') as u32,
                _ => return Err(MelodyError::Syntax),
            }
            i += 1;
        }
        let mut ms = whole_ms / dur;
        if dotted {
            ms += ms / 2;
        }
        let hz = match semitone {
            None => 0,
            Some(st) => {
                let st = st + sharp as u8;
                // b# = c of the next octave
                let (st, oct) = if st == 12 { (0, oct + 1) } else { (st, oct) };
                if oct > 8 {
                    return Err(MelodyError::Syntax);
                }
                note_hz(st, oct as u8)
            }
        };
        m.push(Note { hz, ms: ms.min(u16::MAX as u32) as u16 })?;
    }
    if m.len == 0 {
        return Err(MelodyError::Syntax);
    }
    Ok(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frequencies() {
        assert_eq!(note_hz(9, 4), 440);
        assert_eq!(note_hz(0, 4), 262);
        assert_eq!(note_hz(9, 5), 880);
        assert_eq!(note_hz(9, 3), 220);
        assert_eq!(note_hz(0, 8), 4186);
    }

    #[test]
    fn rtttl() {
        let m = parse("\"test:d=8,o=5,b=120:c,e,4g.,p,c6,a#4\"").unwrap();
        assert_eq!(
            m.as_slice(),
            &[
                Note { hz: 523, ms: 250 },
                Note { hz: 659, ms: 250 },
                Note { hz: 784, ms: 750 },
                Note { hz: 0, ms: 250 },
                Note { hz: 1047, ms: 250 },
                Note { hz: 466, ms: 250 },
            ]
        );
        // no header: defaults d=4, o=5, b=120
        assert_eq!(parse("a").unwrap().as_slice(), &[Note { hz: 880, ms: 500 }]);
        assert_eq!(parse("x").unwrap_err(), MelodyError::Syntax);
        assert_eq!(parse("d=3:c").unwrap_err(), MelodyError::Syntax);
        assert_eq!(parse("").unwrap_err(), MelodyError::Syntax);
    }
}
