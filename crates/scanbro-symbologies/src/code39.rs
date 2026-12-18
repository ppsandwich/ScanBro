//! Code 39 (Standard & Full ASCII) tables, Mod-43 checksum, and encoder (ISO/IEC 16388).

/// 44-entry Code 39 character set in canonical Mod-43 value order (`0..=42`, plus `*` at index 43).
pub const CODE39_ALPHABET: [u8; 44] = *b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ-. $/+%*";

/// 9-bit wide/narrow masks for each character in `CODE39_ALPHABET`.
/// Bit 8 (MSB) = first bar (`b0`), alternating bar/space down to bit 0 = fifth bar (`b4`).
/// `1` = wide (typically 2.5x–3x narrow), `0` = narrow. Every entry has popcount == 3.
pub const CODE39_PATTERNS: [u16; 44] = [
    0x034, // 0: 000110100
    0x121, // 1: 100100001
    0x061, // 2: 001100001
    0x160, // 3: 101100000
    0x031, // 4: 000110001
    0x130, // 5: 100110000
    0x070, // 6: 001110000
    0x025, // 7: 000100101
    0x124, // 8: 100100100
    0x064, // 9: 001100100
    0x109, // A: 100001001
    0x049, // B: 001001001
    0x148, // C: 101001000
    0x019, // D: 000011001
    0x118, // E: 100011000
    0x058, // F: 001011000
    0x00D, // G: 000001101
    0x10C, // H: 100001100
    0x04C, // I: 001001100
    0x01C, // J: 000011100
    0x103, // K: 100000011
    0x043, // L: 001000011
    0x142, // M: 101000010
    0x013, // N: 000010011
    0x112, // O: 100010010
    0x052, // P: 001010010
    0x007, // Q: 000000111
    0x106, // R: 100000110
    0x046, // S: 001000110
    0x016, // T: 000010110
    0x181, // U: 110000001
    0x0C1, // V: 011000001
    0x1C0, // W: 111000000
    0x091, // X: 010010001
    0x190, // Y: 110010000
    0x0D0, // Z: 011010000
    0x085, // -: 010000101
    0x184, // .: 110000100
    0x0C4, // ' ': 011000100
    0x0A8, // $: 010101000
    0x0A2, // /: 010100010
    0x08A, // +: 010001010
    0x02A, // %: 000101010
    0x094, // *: 010010100 (Start/Stop)
];

pub const CODE39_START_STOP_MASK: u16 = 0x094;

/// Look up character from 9-bit wide/narrow pattern mask.
#[inline]
pub fn decode_code39_mask(mask: u16) -> Option<u8> {
    CODE39_PATTERNS
        .iter()
        .position(|&p| p == mask)
        .map(|i| CODE39_ALPHABET[i])
}

/// Compute Mod-43 check character for standard Code 39 data characters (excluding `*`).
pub fn code39_mod43_check(data: &[u8]) -> Option<u8> {
    let mut sum: usize = 0;
    for &ch in data {
        let idx = CODE39_ALPHABET[..43].iter().position(|&c| c == ch)?;
        sum += idx;
    }
    Some(CODE39_ALPHABET[sum % 43])
}

/// Verify optional Mod-43 checksum (last character of `data` is the check digit).
pub fn verify_code39_mod43(data: &[u8]) -> bool {
    if data.len() < 2 {
        return false;
    }
    code39_mod43_check(&data[..data.len() - 1]) == Some(data[data.len() - 1])
}

/// Decode Code 39 Full ASCII escape pairs (`$`, `%`, `/`, `+` followed by `A..=Z`).
pub fn decode_code39_full_ascii(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if matches!(b, b'$' | b'%' | b'/' | b'+') {
            if i + 1 >= bytes.len() {
                return None;
            }
            let next = bytes[i + 1];
            let decoded = match (b, next) {
                (b'$', b'A'..=b'Z') => next - b'A' + 1,
                (b'+', b'A'..=b'Z') => next - b'A' + b'a',
                (b'/', b'A'..=b'O') => next - b'A' + b'!',
                (b'/', b'Z') => b':',
                (b'%', b'A'..=b'E') => next - b'A' + 27,
                (b'%', b'F'..=b'J') => next - b'F' + b';',
                (b'%', b'K'..=b'O') => next - b'K' + b'[',
                (b'%', b'P'..=b'T') => next - b'P' + b'{',
                (b'%', b'U') => 0,
                (b'%', b'V') => b'@',
                (b'%', b'W') => b'`',
                (b'%', b'X'..=b'Z') => 127,
                _ => return None,
            };
            out.push(decoded);
            i += 2;
        } else {
            out.push(b);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// Encode standard Code 39 text (automatically adding `*` start/stop and optional Mod-43 check)
/// into a module bitstream (`1 = bar, 0 = space`) with wide:narrow ratio 3:1 and 10-module quiet zones.
pub fn encode_code39(payload: &str, with_mod43: bool) -> Result<Vec<u8>, &'static str> {
    let upper = payload.to_ascii_uppercase();
    let mut chars: Vec<u8> = Vec::with_capacity(upper.len() + 3);
    chars.push(b'*');
    for b in upper.bytes() {
        if !CODE39_ALPHABET[..43].contains(&b) {
            return Err("Invalid Code 39 character");
        }
        chars.push(b);
    }
    if with_mod43 {
        let chk = code39_mod43_check(&chars[1..]).ok_or("Mod-43 calculation failed")?;
        chars.push(chk);
    }
    chars.push(b'*');

    let mut modules = Vec::with_capacity(chars.len() * 16 + 20);
    modules.extend(core::iter::repeat_n(0u8, 10));
    for (ci, &ch) in chars.iter().enumerate() {
        let idx = CODE39_ALPHABET.iter().position(|&c| c == ch).unwrap();
        let mask = CODE39_PATTERNS[idx];
        let mut is_bar = true;
        for bit in (0..9).rev() {
            let wide = ((mask >> bit) & 1) != 0;
            let w = if wide { 3 } else { 1 };
            let val = if is_bar { 1 } else { 0 };
            modules.extend(core::iter::repeat_n(val, w));
            is_bar = !is_bar;
        }
        if ci + 1 < chars.len() {
            modules.push(0); // inter-character narrow space
        }
    }
    modules.extend(core::iter::repeat_n(0u8, 10));
    Ok(modules)
}
