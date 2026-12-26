//! Reads the contact of a safety relay with Modbus RTU. Nothing is ever written to it.

use serde::{Deserialize, Serialize};

/// Where the contact of the emergency stop is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Relay {
    /// Number of the module on its line.
    pub unit: u8,
    /// Number of the input, counted from 0.
    pub input: u16,
    /// What the input reads while the emergency stop is released.
    #[serde(default = "usually_on")]
    pub safe: bool,
}

fn usually_on() -> bool {
    true
}

/// Bytes of the answer to [`question`].
pub const ANSWER: usize = 6;
const READ_INPUTS: u8 = 2;

fn checksum(bytes: &[u8]) -> [u8; 2] {
    let mut sum = 0xffff_u16;
    for byte in bytes {
        sum ^= u16::from(*byte);
        for _ in 0..8 {
            let odd = sum & 1 == 1;
            sum >>= 1;
            if odd {
                sum ^= 0xa001;
            }
        }
    }
    sum.to_le_bytes()
}

/// Asks for the one input.
pub fn question(relay: &Relay) -> Vec<u8> {
    let [high, low] = relay.input.to_be_bytes();
    let mut frame = vec![relay.unit, READ_INPUTS, high, low, 0, 1];
    let sum = checksum(&frame);
    frame.extend(sum);
    frame
}

/// Whether the emergency stop is released. Every answer that is not exactly right is none.
pub fn released(relay: &Relay, answer: &[u8]) -> Option<bool> {
    let [unit, function, count, bits, low, high] = *answer else {
        return None;
    };
    let whole = checksum(&answer[..4]) == [low, high];
    let fits = unit == relay.unit && function == READ_INPUTS && count == 1 && bits <= 1;
    (whole && fits).then_some((bits == 1) == relay.safe)
}

/// The answer that a module gives.
pub fn answer(unit: u8, on: bool) -> Vec<u8> {
    let mut frame = vec![unit, READ_INPUTS, 1, u8::from(on)];
    let sum = checksum(&frame);
    frame.extend(sum);
    frame
}

#[cfg(test)]
mod tests {
    use super::*;

    const RELAY: Relay = Relay {
        unit: 1,
        input: 0,
        safe: true,
    };

    #[test]
    fn the_checksum_is_that_of_the_standard() {
        assert_eq!(question(&RELAY), [1, 2, 0, 0, 0, 1, 0xb9, 0xca]);
        assert_eq!(answer(1, true), [1, 2, 1, 1, 0x60, 0x48]);
    }

    #[test]
    fn only_a_perfect_answer_counts() {
        assert_eq!(released(&RELAY, &answer(1, true)), Some(true));
        assert_eq!(released(&RELAY, &answer(1, false)), Some(false));
        let turned = Relay {
            safe: false,
            ..RELAY
        };
        assert_eq!(released(&turned, &answer(1, true)), Some(false));
        assert_eq!(released(&RELAY, &answer(2, true)), None);
        assert_eq!(released(&RELAY, &question(&RELAY)), None);
        assert_eq!(released(&RELAY, &[]), None);
        let good = answer(1, true);
        for at in 0..good.len() * 8 {
            let mut bad = good.clone();
            bad[at / 8] ^= 1 << (at % 8);
            assert_eq!(released(&RELAY, &bad), None, "bit {at}");
        }
    }
}
