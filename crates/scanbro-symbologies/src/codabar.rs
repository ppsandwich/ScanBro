//! Codabar tables and encoder (ANSI/AIM BC3-1995).

pub const CODABAR_ALPHABET: [u8; 20] = *b"0123456789-$:/.+ABCD";

/// 7-bit wide/narrow masks `[b0, s0, b1, s1, b2, s2, b3]` (`1` = wide, `0` = narrow).
pub const CODABAR_PATTERNS: [u8; 20] = [
    0x03, // 0: 0000011
    0x06, // 1: 0000110
    0x09, // 2: 0001001
    0x60, // 3: 1100000
    0x12, // 4: 0010010
    0x42, // 5: 1000010
    0x21, // 6: 0100001
    0x24, // 7: 0100100
    0x30, // 8: 0110000
    0x48, // 9: 1001000
    0x0C, // -: 0001100
    0x18, // $: 0011000
    0x45, // :: 1000101
    0x51, // /: 1010001
    0x54, // .: 1010100
    0x15, // +: 0010101
    0x1A, // A: 0011010
    0x29, // B: 0101001
    0x0B, // C: 0001011
    0x0E, // D: 0001110
];

#[inline]
pub fn is_codabar_start_stop(ch: u8) -> bool {
    matches!(ch, b'A' | b'B' | b'C' | b'D')
}

#[inline]
pub fn decode_codabar_mask(mask: u8) -> Option<u8> {
    CODABAR_PATTERNS
        .iter()
        .position(|&p| p == mask)
        .map(|i| CODABAR_ALPHABET[i])
}

/// Encode Codabar payload (must start & end with A/B/C/D, or defaults to wrapping in `A...B` if not).
pub fn encode_codabar(payload: &str) -> Result<Vec<u8>, &'static str> {
    let upper = payload.to_ascii_uppercase();
    if upper.is_empty() {
        return Err("Codabar payload cannot be empty");
    }
    let bytes = upper.as_bytes();
    let has_guards = bytes.len() >= 2
        && is_codabar_start_stop(bytes[0])
        && is_codabar_start_stop(bytes[bytes.len() - 1]);

    let mut full = Vec::with_capacity(bytes.len() + 2);
    if !has_guards {
        full.push(b'A');
        full.extend_from_slice(bytes);
        full.push(b'B');
    } else {
        full.extend_from_slice(bytes);
    }

    for &b in &full[1..full.len() - 1] {
        if !CODABAR_ALPHABET[..16].contains(&b) {
            return Err("Invalid Codabar data character");
        }
    }

    let mut modules = Vec::with_capacity(full.len() * 14 + 20);
    modules.extend(core::iter::repeat_n(0u8, 10));
    for (ci, &ch) in full.iter().enumerate() {
        let idx = CODABAR_ALPHABET.iter().position(|&c| c == ch).unwrap();
        let mask = CODABAR_PATTERNS[idx];
        let mut is_bar = true;
        for bit in (0..7).rev() {
            let wide = ((mask >> bit) & 1) != 0;
            let w = if wide { 3 } else { 1 };
            let val = if is_bar { 1 } else { 0 };
            modules.extend(core::iter::repeat_n(val, w));
            is_bar = !is_bar;
        }
        if ci + 1 < full.len() {
            modules.push(0); // narrow inter-character space
        }
    }
    modules.extend(core::iter::repeat_n(0u8, 10));
    Ok(modules)
}
