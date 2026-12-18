//! EAN-13, EAN-8, UPC-A, and UPC-E tables, checksums, and encoders (ISO/IEC 15420).

/// L-code (and R-code) 4-element module widths for digits 0..=9.
/// - For L-codes (left half, odd parity): `[space, bar, space, bar]`
/// - For R-codes (right half, even parity): `[bar, space, bar, space]`
pub const L_PATTERNS: [[u8; 4]; 10] = [
    [3, 2, 1, 1], // 0
    [2, 2, 2, 1], // 1
    [2, 1, 2, 2], // 2
    [1, 4, 1, 1], // 3
    [1, 1, 3, 2], // 4
    [1, 2, 3, 1], // 5
    [1, 1, 1, 4], // 6
    [1, 3, 1, 2], // 7
    [1, 2, 1, 3], // 8
    [3, 1, 1, 2], // 9
];

/// G-code 4-element module widths (left half, even parity): `[space, bar, space, bar]`.
/// Exact reverse of `L_PATTERNS`.
pub const G_PATTERNS: [[u8; 4]; 10] = [
    [1, 1, 2, 3], // 0
    [1, 2, 2, 2], // 1
    [2, 2, 1, 2], // 2
    [1, 1, 4, 1], // 3
    [2, 3, 1, 1], // 4
    [1, 3, 2, 1], // 5
    [4, 1, 1, 1], // 6
    [2, 1, 3, 1], // 7
    [3, 1, 2, 1], // 8
    [2, 1, 1, 3], // 9
];

/// Parity of a left-half EAN/UPC digit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EanParity {
    /// Odd parity (L-code).
    L,
    /// Even parity (G-code).
    G,
}

/// EAN-13 first-digit parity bitmasks for the 6 left digits.
/// Bit 5 (MSB of 6-bit mask) = 1st left digit, bit 0 = 6th left digit.
/// `0` = L (odd), `1` = G (even).
pub const EAN13_PARITY_MASKS: [u8; 10] = [
    0b000000, // 0: LLLLLL
    0b001011, // 1: LLGLGG
    0b001101, // 2: LLGGLG
    0b001110, // 3: LLGGGL
    0b010011, // 4: LGLLGG
    0b011001, // 5: LGGLLG
    0b011100, // 6: LGGGLL
    0b010101, // 7: LGLGLG
    0b010110, // 8: LGLGGL
    0b011010, // 9: LGGLGL
];

/// UPC-E parity masks for number system 0 (`0` = L/odd, `1` = G/even).
/// Number system 1 uses `UPCE_PARITY_MASKS_NS0[check] ^ 0b111111`.
pub const UPCE_PARITY_MASKS_NS0: [u8; 10] = [
    0b111000, // 0: EEEOOO
    0b110100, // 1: EEOEOO
    0b110010, // 2: EEOOEO
    0b110001, // 3: EEOOOE
    0b101100, // 4: EOEEOO
    0b100110, // 5: EOOEEO
    0b100011, // 6: EOOOEE
    0b101010, // 7: EOEOEO
    0b101001, // 8: EOEOOE
    0b100101, // 9: EOOEOE
];

/// Compute standard GS1/EAN/UPC Modulo-10 check digit from data digits (excluding check digit).
/// Works for EAN-13 (12 data digits), EAN-8 (7 data digits), UPC-A (11 data digits), ITF-14 (13 data digits).
pub fn ean_upc_check_digit(data_digits: &[u8]) -> u8 {
    // Weight 3 on rightmost data digit, alternating 3, 1, 3, 1 moving left.
    let mut sum: u32 = 0;
    for (i, &d) in data_digits.iter().rev().enumerate() {
        let weight = if i % 2 == 0 { 3 } else { 1 };
        sum += d as u32 * weight;
    }
    ((10 - (sum % 10)) % 10) as u8
}

/// Verify full digit slice (including trailing check digit) against Mod-10 checksum.
pub fn verify_ean_upc_checksum(digits: &[u8]) -> bool {
    if digits.len() < 2 {
        return false;
    }
    let expected = ean_upc_check_digit(&digits[..digits.len() - 1]);
    digits[digits.len() - 1] == expected
}

/// Look up EAN-13 first digit from a 6-bit L/G parity mask.
#[inline]
pub fn ean13_first_digit_from_parity(mask: u8) -> Option<u8> {
    EAN13_PARITY_MASKS
        .iter()
        .position(|&m| m == mask)
        .map(|i| i as u8)
}

/// Look up UPC-E `(number_system, check_digit)` from a 6-bit L/G parity mask.
pub fn upce_from_parity(mask: u8) -> Option<(u8, u8)> {
    if let Some(check) = UPCE_PARITY_MASKS_NS0.iter().position(|&m| m == mask) {
        return Some((0, check as u8));
    }
    let inv = mask ^ 0b111111;
    if let Some(check) = UPCE_PARITY_MASKS_NS0.iter().position(|&m| m == inv) {
        return Some((1, check as u8));
    }
    None
}

/// Expand an 8-digit UPC-E (`[ns, d1, d2, d3, d4, d5, d6, check]`) to 12-digit UPC-A.
pub fn expand_upce_to_upca(upce: &[u8; 8]) -> [u8; 12] {
    let ns = upce[0];
    let (d1, d2, d3, d4, d5, d6) = (upce[1], upce[2], upce[3], upce[4], upce[5], upce[6]);
    let check = upce[7];
    match d6 {
        0..=2 => [ns, d1, d2, d6, 0, 0, 0, 0, d3, d4, d5, check],
        3 => [ns, d1, d2, d3, 0, 0, 0, 0, 0, d4, d5, check],
        4 => [ns, d1, d2, d3, d4, 0, 0, 0, 0, 0, d5, check],
        _ => [ns, d1, d2, d3, d4, d5, 0, 0, 0, 0, d6, check],
    }
}

/// Ideal 7-module binary reflectance pattern (`0.0 = bar`, `1.0 = space`) for an L/G/R digit.
pub fn ideal_digit_modules(digit: u8, is_right: bool, parity: EanParity) -> [f32; 7] {
    let widths = if is_right {
        L_PATTERNS[digit as usize]
    } else {
        match parity {
            EanParity::L => L_PATTERNS[digit as usize],
            EanParity::G => G_PATTERNS[digit as usize],
        }
    };
    let mut out = [1.0f32; 7];
    let mut pos = 0;
    // Left half starts with space (1.0), right half starts with bar (0.0)
    let mut is_bar = is_right;
    for &w in &widths {
        let val = if is_bar { 0.0 } else { 1.0 };
        for _ in 0..w {
            out[pos] = val;
            pos += 1;
        }
        is_bar = !is_bar;
    }
    out
}

fn push_runs(modules: &mut Vec<u8>, widths: &[u8], start_bar: bool) {
    let mut is_bar = start_bar;
    for &w in widths {
        let bit = if is_bar { 1 } else { 0 };
        for _ in 0..w {
            modules.push(bit);
        }
        is_bar = !is_bar;
    }
}

/// Encode a 13-digit EAN-13 string (with valid checksum) into a module bitstream (`1 = bar, 0 = space`)
/// including quiet zones (11 modules left, 7 modules right).
pub fn encode_ean13(payload: &str) -> Result<Vec<u8>, &'static str> {
    let digits: Vec<u8> = payload
        .bytes()
        .map(|b| {
            if b.is_ascii_digit() {
                Ok(b - b'0')
            } else {
                Err("EAN-13 must contain only ASCII digits")
            }
        })
        .collect::<Result<_, _>>()?;
    if digits.len() != 13 {
        return Err("EAN-13 must be 13 digits");
    }
    if !verify_ean_upc_checksum(&digits) {
        return Err("Invalid EAN-13 check digit");
    }
    let mask = EAN13_PARITY_MASKS[digits[0] as usize];
    let mut m = Vec::with_capacity(113);
    m.extend(core::iter::repeat_n(0u8, 11)); // Left quiet zone
    m.extend_from_slice(&[1, 0, 1]); // Start guard
    for i in 0..6 {
        let bit = (mask >> (5 - i)) & 1;
        let pat = if bit == 0 {
            L_PATTERNS[digits[1 + i] as usize]
        } else {
            G_PATTERNS[digits[1 + i] as usize]
        };
        push_runs(&mut m, &pat, false);
    }
    m.extend_from_slice(&[0, 1, 0, 1, 0]); // Center guard
    for i in 0..6 {
        let pat = L_PATTERNS[digits[7 + i] as usize];
        push_runs(&mut m, &pat, true);
    }
    m.extend_from_slice(&[1, 0, 1]); // End guard
    m.extend(core::iter::repeat_n(0u8, 11)); // Right quiet zone
    Ok(m)
}

/// Encode a 12-digit UPC-A string (valid checksum) into module bitstream (`1 = bar, 0 = space`).
pub fn encode_upca(payload: &str) -> Result<Vec<u8>, &'static str> {
    if payload.len() != 12 {
        return Err("UPC-A must be 12 digits");
    }
    let ean13 = format!("0{payload}");
    encode_ean13(&ean13)
}

/// Encode an 8-digit EAN-8 string (valid checksum) into module bitstream (`1 = bar, 0 = space`).
pub fn encode_ean8(payload: &str) -> Result<Vec<u8>, &'static str> {
    let digits: Vec<u8> = payload
        .bytes()
        .map(|b| {
            if b.is_ascii_digit() {
                Ok(b - b'0')
            } else {
                Err("EAN-8 must contain only ASCII digits")
            }
        })
        .collect::<Result<_, _>>()?;
    if digits.len() != 8 {
        return Err("EAN-8 must be 8 digits");
    }
    if !verify_ean_upc_checksum(&digits) {
        return Err("Invalid EAN-8 check digit");
    }
    let mut m = Vec::with_capacity(89);
    m.extend(core::iter::repeat_n(0u8, 11));
    m.extend_from_slice(&[1, 0, 1]);
    for &d in &digits[0..4] {
        push_runs(&mut m, &L_PATTERNS[d as usize], false);
    }
    m.extend_from_slice(&[0, 1, 0, 1, 0]);
    for &d in &digits[4..8] {
        push_runs(&mut m, &L_PATTERNS[d as usize], true);
    }
    m.extend_from_slice(&[1, 0, 1]);
    m.extend(core::iter::repeat_n(0u8, 11));
    Ok(m)
}

/// Encode an 8-digit UPC-E string (`[ns, d1..d6, check]`) into module bitstream (`1 = bar, 0 = space`).
pub fn encode_upce(payload: &str) -> Result<Vec<u8>, &'static str> {
    let digits: Vec<u8> = payload
        .bytes()
        .map(|b| {
            if b.is_ascii_digit() {
                Ok(b - b'0')
            } else {
                Err("UPC-E must contain only ASCII digits")
            }
        })
        .collect::<Result<_, _>>()?;
    if digits.len() != 8 || digits[0] > 1 {
        return Err("UPC-E must be 8 digits starting with 0 or 1");
    }
    let arr: [u8; 8] = digits.try_into().unwrap();
    let expanded = expand_upce_to_upca(&arr);
    if !verify_ean_upc_checksum(&expanded) {
        return Err("Invalid UPC-E check digit");
    }
    let mut mask = UPCE_PARITY_MASKS_NS0[arr[7] as usize];
    if arr[0] == 1 {
        mask ^= 0b111111;
    }
    let mut m = Vec::with_capacity(73);
    m.extend(core::iter::repeat_n(0u8, 11));
    m.extend_from_slice(&[1, 0, 1]); // Start guard
    for i in 0..6 {
        let bit = (mask >> (5 - i)) & 1;
        let pat = if bit == 0 {
            L_PATTERNS[arr[1 + i] as usize]
        } else {
            G_PATTERNS[arr[1 + i] as usize]
        };
        push_runs(&mut m, &pat, false);
    }
    m.extend_from_slice(&[0, 1, 0, 1, 0, 1]); // 6-module UPC-E end guard
    m.extend(core::iter::repeat_n(0u8, 11));
    Ok(m)
}
