//! Code 93 tables, dual Mod-47 (`C` & `K`) checksums, and encoder.

/// 47 data values (`0..=46`) + Start/Stop (`47`).
/// Indices `43..=46` are the 4 shift characters `($)`, `(%)`, `(/)`, `(+)`.
pub const CODE93_ALPHABET: [u8; 47] = *b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ-. $/+%abcd";

/// 48 6-element Code 93 patterns `[b1, s1, b2, s2, b3, s3]`, each summing to 9 modules.
pub const CODE93_PATTERNS: [[u8; 6]; 48] = [
    [1, 3, 1, 1, 1, 2], // 0
    [1, 1, 1, 2, 1, 3], // 1
    [1, 1, 1, 3, 1, 2], // 2
    [1, 1, 1, 4, 1, 1], // 3
    [1, 2, 1, 1, 1, 3], // 4
    [1, 2, 1, 2, 1, 2], // 5
    [1, 2, 1, 3, 1, 1], // 6
    [1, 1, 1, 1, 1, 4], // 7
    [1, 3, 1, 2, 1, 1], // 8
    [1, 4, 1, 1, 1, 1], // 9
    [2, 1, 1, 1, 1, 3], // 10: A
    [2, 1, 1, 2, 1, 2], // 11: B
    [2, 1, 1, 3, 1, 1], // 12: C
    [2, 2, 1, 1, 1, 2], // 13: D
    [2, 2, 1, 2, 1, 1], // 14: E
    [2, 3, 1, 1, 1, 1], // 15: F
    [1, 1, 2, 1, 1, 3], // 16: G
    [1, 1, 2, 2, 1, 2], // 17: H
    [1, 1, 2, 3, 1, 1], // 18: I
    [1, 2, 2, 1, 1, 2], // 19: J
    [1, 3, 2, 1, 1, 1], // 20: K
    [1, 1, 1, 1, 2, 3], // 21: L
    [1, 1, 1, 2, 2, 2], // 22: M
    [1, 1, 1, 3, 2, 1], // 23: N
    [1, 2, 1, 1, 2, 2], // 24: O
    [1, 3, 1, 1, 2, 1], // 25: P
    [2, 1, 2, 1, 1, 2], // 26: Q
    [2, 1, 2, 2, 1, 1], // 27: R
    [2, 1, 1, 1, 2, 2], // 28: S
    [2, 1, 1, 2, 2, 1], // 29: T
    [2, 2, 1, 1, 2, 1], // 30: U
    [2, 2, 2, 1, 1, 1], // 31: V
    [1, 1, 2, 1, 2, 2], // 32: W
    [1, 1, 2, 2, 2, 1], // 33: X
    [1, 2, 2, 1, 2, 1], // 34: Y
    [1, 2, 3, 1, 1, 1], // 35: Z
    [1, 2, 1, 1, 3, 1], // 36: -
    [3, 1, 1, 1, 1, 2], // 37: .
    [3, 1, 1, 2, 1, 1], // 38: ' '
    [3, 2, 1, 1, 1, 1], // 39: $
    [1, 1, 2, 1, 3, 1], // 40: /
    [1, 1, 3, 1, 2, 1], // 41: +
    [2, 1, 1, 1, 3, 1], // 42: %
    [1, 2, 1, 2, 2, 1], // 43: ($)
    [3, 1, 2, 1, 1, 1], // 44: (%)
    [3, 1, 1, 1, 2, 1], // 45: (/)
    [1, 2, 2, 2, 1, 1], // 46: (+)
    [1, 1, 1, 1, 4, 1], // 47: Start/Stop
];

pub const CODE93_START_STOP: u8 = 47;

#[inline]
pub const fn code93_e2e(p: [u8; 6]) -> [u8; 4] {
    [p[0] + p[1], p[1] + p[2], p[2] + p[3], p[3] + p[4]]
}

fn mod47_check(values: &[u8], max_weight: usize) -> u8 {
    let mut weight = 1usize;
    let mut sum = 0usize;
    for &v in values.iter().rev() {
        sum += (v as usize) * weight;
        weight += 1;
        if weight > max_weight {
            weight = 1;
        }
    }
    (sum % 47) as u8
}

/// Verify Code 93 dual Mod-47 check characters `C` (max weight 20) and `K` (max weight 15).
/// `values` contains `[data..., C, K]` (excluding Start/Stop).
pub fn verify_code93_checksum(values: &[u8]) -> bool {
    if values.len() < 3 {
        return false;
    }
    let n = values.len();
    let c_expected = mod47_check(&values[..n - 2], 20);
    if values[n - 2] != c_expected {
        return false;
    }
    let k_expected = mod47_check(&values[..n - 1], 15);
    values[n - 1] == k_expected
}

/// Decode verified Code 93 value slice `[data..., C, K]` into string (resolving shift escapes).
pub fn decode_code93_values(values: &[u8]) -> Option<String> {
    if !verify_code93_checksum(values) {
        return None;
    }
    let data = &values[..values.len() - 2];
    let mut out = Vec::with_capacity(data.len());
    let mut i = 0;
    while i < data.len() {
        let v = data[i];
        if v < 43 {
            out.push(CODE93_ALPHABET[v as usize]);
            i += 1;
        } else if (43..=46).contains(&v) {
            if i + 1 >= data.len() {
                return None;
            }
            let next = data[i + 1];
            if !(10..=35).contains(&next) {
                return None;
            }
            let letter = b'A' + (next - 10);
            let ch = match v {
                43 => letter - b'A' + 1, // ($) A-Z -> 1..26
                44 => match letter {
                    b'A'..=b'E' => letter - b'A' + 27,
                    b'F'..=b'J' => letter - b'F' + b';',
                    b'K'..=b'O' => letter - b'K' + b'[',
                    b'P'..=b'T' => letter - b'P' + b'{',
                    b'U' => 0,
                    b'V' => b'@',
                    b'W' => b'`',
                    b'X'..=b'Z' => 127,
                    _ => return None,
                },
                45 => match letter {
                    b'A'..=b'O' => letter - b'A' + b'!',
                    b'Z' => b':',
                    _ => return None,
                },
                46 => letter - b'A' + b'a', // (+) A-Z -> a-z
                _ => return None,
            };
            out.push(ch);
            i += 2;
        } else {
            return None;
        }
    }
    String::from_utf8(out).ok()
}

/// Encode uppercase standard Code 93 characters into a module bitstream (`1 = bar, 0 = space`).
pub fn encode_code93(payload: &str) -> Result<Vec<u8>, &'static str> {
    let upper = payload.to_ascii_uppercase();
    let mut vals = Vec::with_capacity(upper.len() + 2);
    for b in upper.bytes() {
        let idx = CODE93_ALPHABET[..43]
            .iter()
            .position(|&c| c == b)
            .ok_or("Invalid Code 93 character")?;
        vals.push(idx as u8);
    }
    if vals.is_empty() {
        return Err("Code 93 payload cannot be empty");
    }
    let c = mod47_check(&vals, 20);
    vals.push(c);
    let k = mod47_check(&vals, 15);
    vals.push(k);

    let mut modules = Vec::with_capacity((vals.len() + 2) * 9 + 21);
    modules.extend(core::iter::repeat_n(0u8, 10));
    let push_sym = |modules: &mut Vec<u8>, sym: u8| {
        let pat = CODE93_PATTERNS[sym as usize];
        let mut is_bar = true;
        for &w in &pat {
            let bit = if is_bar { 1 } else { 0 };
            modules.extend(core::iter::repeat_n(bit, w as usize));
            is_bar = !is_bar;
        }
    };
    push_sym(&mut modules, CODE93_START_STOP);
    for &v in &vals {
        push_sym(&mut modules, v);
    }
    push_sym(&mut modules, CODE93_START_STOP);
    modules.push(1); // Termination bar
    modules.extend(core::iter::repeat_n(0u8, 10));
    Ok(modules)
}
