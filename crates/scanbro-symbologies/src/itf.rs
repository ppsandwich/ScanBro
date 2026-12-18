//! Interleaved 2 of 5 (ITF & ITF-14) tables, checksums, and encoder (ISO/IEC 16390).

use crate::ean_upc::verify_ean_upc_checksum;

/// 5-bit wide/narrow masks for digits `0..=9` (`1` = wide, `0` = narrow; exactly 2 bits set).
/// Bit 4 (MSB) = first element .. bit 0 = fifth element.
pub const ITF_PATTERNS: [u8; 10] = [
    0b00110, // 0: N N W W N
    0b10001, // 1: W N N N W
    0b01001, // 2: N W N N W
    0b11000, // 3: W W N N N
    0b00101, // 4: N N W N W
    0b10100, // 5: W N W N N
    0b01100, // 6: N W W N N
    0b00011, // 7: N N N W W
    0b10010, // 8: W N N W N
    0b01010, // 9: N W N W N
];

#[inline]
pub fn decode_itf_mask(mask: u8) -> Option<u8> {
    ITF_PATTERNS
        .iter()
        .position(|&p| p == mask)
        .map(|i| i as u8)
}

/// Verify ITF-14 (14 digits with mandatory Mod-10 check digit).
pub fn verify_itf14(digits: &[u8]) -> bool {
    digits.len() == 14 && verify_ean_upc_checksum(digits)
}

/// Encode an even-length digit string into an ITF module bitstream (`1 = bar, 0 = space`)
/// with 3:1 wide:narrow ratio and 10-module quiet zones.
pub fn encode_itf(payload: &str) -> Result<Vec<u8>, &'static str> {
    let digits: Vec<u8> = payload
        .bytes()
        .map(|b| {
            if b.is_ascii_digit() {
                Ok(b - b'0')
            } else {
                Err("ITF must contain only ASCII digits")
            }
        })
        .collect::<Result<_, _>>()?;
    if digits.len() < 2 || digits.len() % 2 != 0 {
        return Err("ITF requires an even number of digits (>= 2)");
    }

    let mut modules = Vec::with_capacity(digits.len() * 9 + 30);
    modules.extend(core::iter::repeat_n(0u8, 10));
    // Start pattern: N bar, N space, N bar, N space
    modules.extend_from_slice(&[1, 0, 1, 0]);
    for pair in digits.chunks_exact(2) {
        let bar_mask = ITF_PATTERNS[pair[0] as usize];
        let spc_mask = ITF_PATTERNS[pair[1] as usize];
        for bit in (0..5).rev() {
            let bw = if ((bar_mask >> bit) & 1) != 0 { 3 } else { 1 };
            let sw = if ((spc_mask >> bit) & 1) != 0 { 3 } else { 1 };
            modules.extend(core::iter::repeat_n(1u8, bw));
            modules.extend(core::iter::repeat_n(0u8, sw));
        }
    }
    // Stop pattern: W bar (3), N space (1), N bar (1)
    modules.extend_from_slice(&[1, 1, 1, 0, 1]);
    modules.extend(core::iter::repeat_n(0u8, 10));
    Ok(modules)
}
