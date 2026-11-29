//! Key debouncing: a key's state is only accepted after its raw level has been
//! stable for `DEBOUNCE_MS`. Works per key on a bitmask of up to 32 keys.

pub const DEBOUNCE_MS: u32 = 20;

#[derive(Default)]
pub struct Debouncer {
    stable: u32,
    candidate: u32,
    /// Time each key's raw level last changed.
    since: [u32; 32],
}

/// Result of one update.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeyEvents {
    /// Debounced state, bit n set = key n held.
    pub held: u32,
    /// Keys that went down in this update.
    pub pressed: u32,
    /// Keys that went up in this update.
    pub released: u32,
}

impl Debouncer {
    pub const fn new() -> Self {
        Self { stable: 0, candidate: 0, since: [0; 32] }
    }

    /// Feed the raw key bitmask; call as often as possible (at least every few ms).
    pub fn update(&mut self, raw: u32, now_ms: u32) -> KeyEvents {
        let changed = raw ^ self.candidate;
        for bit in 0..32 {
            if changed & (1 << bit) != 0 {
                self.since[bit] = now_ms;
            }
        }
        self.candidate = raw;

        let mut next = self.stable;
        for bit in 0..32 {
            let m = 1u32 << bit;
            if (self.candidate ^ self.stable) & m != 0
                && now_ms.wrapping_sub(self.since[bit]) >= DEBOUNCE_MS
            {
                next = (next & !m) | (self.candidate & m);
            }
        }
        let ev = KeyEvents { held: next, pressed: next & !self.stable, released: self.stable & !next };
        self.stable = next;
        ev
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bouncing_press_gives_one_event() {
        let mut d = Debouncer::new();
        let mut presses = 0;
        // bounce for 8 ms, then stable low (pressed) for 50 ms, then bounce on release
        let raw = |t: u32| -> u32 {
            match t {
                0..10 => 0,
                10..18 => (t % 2) as u32,
                18..70 => 1,
                70..76 => (t % 2) as u32,
                _ => 0,
            }
        };
        let mut releases = 0;
        for t in 0..200 {
            let e = d.update(raw(t), t);
            presses += e.pressed.count_ones();
            releases += e.released.count_ones();
        }
        assert_eq!((presses, releases), (1, 1));
    }

    #[test]
    fn short_glitch_is_ignored() {
        let mut d = Debouncer::new();
        for t in 0..100 {
            let raw = if (40..45).contains(&t) { 1 << 3 } else { 0 };
            assert_eq!(d.update(raw, t).pressed, 0);
        }
    }

    #[test]
    fn keys_are_independent() {
        let mut d = Debouncer::new();
        let mut pressed = 0;
        for t in 0..100 {
            // key 0 held from t=0, key 1 bouncing all the time
            let raw = 1 | if t % 3 == 0 { 2 } else { 0 };
            pressed |= d.update(raw, t).pressed;
        }
        assert_eq!(pressed, 1);
    }
}
