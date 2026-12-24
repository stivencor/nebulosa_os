//! Keyboard input (NBL-36): PS/2 scancode set 1 decoding as pure logic.
//!
//! The arch drivers feed raw port-0x60 bytes; the kernel consumes
//! `KeyEvent`s. No register access here (registers live in `arch/*`) —
//! this module is host-testable.

/// Decoded key identity (subset used by the kernel spike).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyCode {
    A,
    B,
    C,
    D,
    E,
    F,
    G,
    H,
    I,
    J,
    K,
    L,
    M,
    N,
    O,
    P,
    Q,
    R,
    S,
    T,
    U,
    V,
    W,
    X,
    Y,
    Z,
    D1,
    D2,
    D3,
    D4,
    D5,
    D6,
    D7,
    D8,
    D9,
    D0,
    Enter,
    Backspace,
    Escape,
    Space,
}

/// Press or release.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyEventKind {
    Press,
    Release,
}

/// A decoded event: the key, the kind, and the printable ASCII byte when the
/// key maps to one (letters upper-case under shift, shifted digit symbols).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyEvent {
    pub code: KeyCode,
    pub kind: KeyEventKind,
    pub ascii: Option<u8>,
}

/// Scancode set 1 decoder with shift tracking. Extended codes (0xE0 prefix —
/// arrows, right ctrl/alt) are consumed and skipped in the spike.
#[derive(Debug, Default)]
pub struct Decoder {
    shift: bool,
    extended: bool,
}

/// Event source trait (NBL-37): the kernel polls decoded events without
/// knowing the underlying driver (PS/2 on x86_64, nothing on virt/aarch64).
pub trait KeyEventSource {
    fn read_event(&mut self) -> Option<KeyEvent>;
}

const LSHIFT_MAKE: u8 = 0x2A;
const RSHIFT_MAKE: u8 = 0x36;
const LSHIFT_BREAK: u8 = 0xAA;
const RSHIFT_BREAK: u8 = 0xB6;
const EXTENDED_PREFIX: u8 = 0xE0;

impl Decoder {
    pub const fn new() -> Self {
        Self {
            shift: false,
            extended: false,
        }
    }

    /// Feeds one raw byte; returns the decoded event when the byte completes
    /// one (make/break of a mapped key).
    pub fn feed(&mut self, byte: u8) -> Option<KeyEvent> {
        // Extended prefix: swallow the following byte(s) (single-byte pair
        // only in the spike — E0 2A/E0 B7 print-screen pairs are dropped by
        // the second E0 skip).
        if self.extended {
            self.extended = false;
            return None;
        }
        if byte == EXTENDED_PREFIX {
            self.extended = true;
            return None;
        }

        // Shift make/break track the modifier; they produce no event.
        if byte == LSHIFT_MAKE || byte == RSHIFT_MAKE {
            self.shift = true;
            return None;
        }
        if byte == LSHIFT_BREAK || byte == RSHIFT_BREAK {
            self.shift = false;
            return None;
        }

        let kind = if byte & 0x80 != 0 {
            KeyEventKind::Release
        } else {
            KeyEventKind::Press
        };
        let code = byte & 0x7F;

        if kind == KeyEventKind::Release {
            // Release of a mapped key: same identity, no ASCII.
            return code_key(code).map(|k| KeyEvent {
                code: k,
                kind,
                ascii: None,
            });
        }

        let (k, ascii) = code_key_shift(code, self.shift)?;
        Some(KeyEvent {
            code: k,
            kind,
            ascii,
        })
    }
}

/// Maps a make code to a key identity; `None` for unmapped codes.
fn code_key(code: u8) -> Option<KeyCode> {
    code_key_shift(code, false).map(|(k, _)| k)
}

/// Maps a make code to (key, ascii-with-shift). `None` for unmapped codes.
fn code_key_shift(code: u8, shift: bool) -> Option<(KeyCode, Option<u8>)> {
    // Letters: ascii is the uppercase letter under shift, lower otherwise.
    let letter = |k: KeyCode, upper: u8| -> Option<(KeyCode, Option<u8>)> {
        Some((k, if shift { Some(upper) } else { Some(upper + 32) }))
    };
    match code {
        0x1E => letter(KeyCode::A, b'A'),
        0x30 => letter(KeyCode::B, b'B'),
        0x2E => letter(KeyCode::C, b'C'),
        0x20 => letter(KeyCode::D, b'D'),
        0x12 => letter(KeyCode::E, b'E'),
        0x21 => letter(KeyCode::F, b'F'),
        0x22 => letter(KeyCode::G, b'G'),
        0x23 => letter(KeyCode::H, b'H'),
        0x17 => letter(KeyCode::I, b'I'),
        0x24 => letter(KeyCode::J, b'J'),
        0x25 => letter(KeyCode::K, b'K'),
        0x26 => letter(KeyCode::L, b'L'),
        0x32 => letter(KeyCode::M, b'M'),
        0x31 => letter(KeyCode::N, b'N'),
        0x18 => letter(KeyCode::O, b'O'),
        0x19 => letter(KeyCode::P, b'P'),
        0x10 => letter(KeyCode::Q, b'Q'),
        0x13 => letter(KeyCode::R, b'R'),
        0x1F => letter(KeyCode::S, b'S'),
        0x14 => letter(KeyCode::T, b'T'),
        0x16 => letter(KeyCode::U, b'U'),
        0x2F => letter(KeyCode::V, b'V'),
        0x11 => letter(KeyCode::W, b'W'),
        0x2D => letter(KeyCode::X, b'X'),
        0x15 => letter(KeyCode::Y, b'Y'),
        0x2C => letter(KeyCode::Z, b'Z'),
        0x02 => digit(KeyCode::D1, b'1', b'!', shift),
        0x03 => digit(KeyCode::D2, b'2', b'@', shift),
        0x04 => digit(KeyCode::D3, b'3', b'#', shift),
        0x05 => digit(KeyCode::D4, b'4', b'$', shift),
        0x06 => digit(KeyCode::D5, b'5', b'%', shift),
        0x07 => digit(KeyCode::D6, b'6', b'^', shift),
        0x08 => digit(KeyCode::D7, b'7', b'&', shift),
        0x09 => digit(KeyCode::D8, b'8', b'*', shift),
        0x0A => digit(KeyCode::D9, b'9', b'(', shift),
        0x0B => digit(KeyCode::D0, b'0', b')', shift),
        0x1C => Some((KeyCode::Enter, Some(b'\n'))),
        0x0E => Some((KeyCode::Backspace, Some(0x08))),
        0x01 => Some((KeyCode::Escape, Some(0x1B))),
        0x39 => Some((KeyCode::Space, Some(b' '))),
        _ => None,
    }
}

fn digit(k: KeyCode, plain: u8, shifted: u8, shift: bool) -> Option<(KeyCode, Option<u8>)> {
    Some((k, Some(if shift { shifted } else { plain })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letter_press_and_release() {
        let mut d = Decoder::new();
        let ev = d.feed(0x1E).expect("A make decodes");
        assert_eq!(
            ev,
            KeyEvent {
                code: KeyCode::A,
                kind: KeyEventKind::Press,
                ascii: Some(b'a')
            }
        );
        let ev = d.feed(0x9E).expect("A break decodes");
        assert_eq!(ev.kind, KeyEventKind::Release);
        assert_eq!(ev.ascii, None);
    }

    #[test]
    fn shift_yields_uppercase() {
        let mut d = Decoder::new();
        assert!(d.feed(LSHIFT_MAKE).is_none());
        let ev = d.feed(0x1E).expect("shifted A make decodes");
        assert_eq!(ev.ascii, Some(b'A'));
        assert!(d.feed(LSHIFT_BREAK).is_none());
        let ev = d.feed(0x1E).expect("unshifted A make decodes");
        assert_eq!(ev.ascii, Some(b'a'));
    }

    #[test]
    fn right_shift_also_tracks() {
        let mut d = Decoder::new();
        assert!(d.feed(RSHIFT_MAKE).is_none());
        let ev = d.feed(0x30).expect("B make decodes");
        assert_eq!(ev.ascii, Some(b'B'));
    }

    #[test]
    fn digits_and_shifted_symbols() {
        let mut d = Decoder::new();
        let ev = d.feed(0x02).expect("1 make decodes");
        assert_eq!(ev.ascii, Some(b'1'));
        assert!(d.feed(LSHIFT_MAKE).is_none());
        let ev = d.feed(0x02).expect("shifted 1 make decodes");
        assert_eq!(ev.ascii, Some(b'!'));
    }

    #[test]
    fn extended_prefix_is_consumed() {
        let mut d = Decoder::new();
        assert!(d.feed(EXTENDED_PREFIX).is_none());
        assert!(d.feed(0x48).is_none(), "E0 48 (up arrow) skipped");
        // The stream continues cleanly after the skipped pair.
        let ev = d.feed(0x39).expect("space decodes after extended pair");
        assert_eq!(ev.code, KeyCode::Space);
    }

    #[test]
    fn unmapped_codes_yield_none() {
        let mut d = Decoder::new();
        assert!(d.feed(0x5D).is_none(), "menu key unmapped in the spike");
        assert!(d.feed(0xDD).is_none(), "menu break unmapped");
    }

    #[test]
    fn space_enter_escape() {
        let mut d = Decoder::new();
        assert_eq!(d.feed(0x39).unwrap().ascii, Some(b' '));
        assert_eq!(d.feed(0x1C).unwrap().ascii, Some(b'\n'));
        assert_eq!(d.feed(0x01).unwrap().ascii, Some(0x1B));
    }
}
