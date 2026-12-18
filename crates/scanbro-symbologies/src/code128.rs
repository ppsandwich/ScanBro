//! Code 128 & GS1-128 tables, checksum, decoder state machine, and encoder (ISO/IEC 15417).

/// 106 standard 6-element Code 128 patterns `[b1, s1, b2, s2, b3, s3]`, each summing to 11 modules.
pub const CODE128_PATTERNS: [[u8; 6]; 106] = [
    [2, 1, 2, 2, 2, 2], // 0
    [2, 2, 2, 1, 2, 2], // 1
    [2, 2, 2, 2, 2, 1], // 2
    [1, 2, 1, 2, 2, 3], // 3
    [1, 2, 1, 3, 2, 2], // 4
    [1, 3, 1, 2, 2, 2], // 5
    [1, 2, 2, 2, 1, 3], // 6
    [1, 2, 2, 3, 1, 2], // 7
    [1, 3, 2, 2, 1, 2], // 8
    [2, 2, 1, 2, 1, 3], // 9
    [2, 2, 1, 3, 1, 2], // 10
    [2, 3, 1, 2, 1, 2], // 11
    [1, 1, 2, 2, 3, 2], // 12
    [1, 2, 2, 1, 3, 2], // 13
    [1, 2, 2, 2, 3, 1], // 14
    [1, 1, 3, 2, 2, 2], // 15
    [1, 2, 3, 1, 2, 2], // 16
    [1, 2, 3, 2, 2, 1], // 17
    [2, 2, 3, 2, 1, 1], // 18
    [2, 2, 1, 1, 3, 2], // 19
    [2, 2, 1, 2, 3, 1], // 20
    [2, 1, 3, 2, 1, 2], // 21
    [2, 2, 3, 1, 1, 2], // 22
    [3, 1, 2, 1, 3, 1], // 23
    [3, 1, 1, 2, 2, 2], // 24
    [3, 2, 1, 1, 2, 2], // 25
    [3, 2, 1, 2, 2, 1], // 26
    [3, 1, 2, 2, 1, 2], // 27
    [3, 2, 2, 1, 1, 2], // 28
    [3, 2, 2, 2, 1, 1], // 29
    [2, 1, 2, 1, 2, 3], // 30
    [2, 1, 2, 3, 2, 1], // 31
    [2, 3, 2, 1, 2, 1], // 32
    [1, 1, 1, 3, 2, 3], // 33
    [1, 3, 1, 1, 2, 3], // 34
    [1, 3, 1, 3, 2, 1], // 35
    [1, 1, 2, 3, 1, 3], // 36
    [1, 3, 2, 1, 1, 3], // 37
    [1, 3, 2, 3, 1, 1], // 38
    [2, 1, 1, 3, 1, 3], // 39
    [2, 3, 1, 1, 1, 3], // 40
    [2, 3, 1, 3, 1, 1], // 41
    [1, 1, 2, 1, 3, 3], // 42
    [1, 1, 2, 3, 3, 1], // 43
    [1, 3, 2, 1, 3, 1], // 44
    [1, 1, 3, 1, 2, 3], // 45
    [1, 1, 3, 3, 2, 1], // 46
    [1, 3, 3, 1, 2, 1], // 47
    [3, 1, 3, 1, 2, 1], // 48
    [2, 1, 1, 3, 3, 1], // 49
    [2, 3, 1, 1, 3, 1], // 50
    [2, 1, 3, 1, 1, 3], // 51
    [2, 1, 3, 3, 1, 1], // 52
    [2, 1, 3, 1, 3, 1], // 53
    [3, 1, 1, 1, 2, 3], // 54
    [3, 1, 1, 3, 2, 1], // 55
    [3, 3, 1, 1, 2, 1], // 56
    [3, 1, 2, 1, 1, 3], // 57
    [3, 1, 2, 3, 1, 1], // 58
    [3, 3, 2, 1, 1, 1], // 59
    [3, 1, 4, 1, 1, 1], // 60
    [2, 2, 1, 4, 1, 1], // 61
    [4, 3, 1, 1, 1, 1], // 62
    [1, 1, 1, 2, 2, 4], // 63
    [1, 1, 1, 4, 2, 2], // 64
    [1, 2, 1, 1, 2, 4], // 65
    [1, 2, 1, 4, 2, 1], // 66
    [1, 4, 1, 1, 2, 2], // 67
    [1, 4, 1, 2, 2, 1], // 68
    [1, 1, 2, 2, 1, 4], // 69
    [1, 1, 2, 4, 1, 2], // 70
    [1, 2, 2, 1, 1, 4], // 71
    [1, 2, 2, 4, 1, 1], // 72
    [1, 4, 2, 1, 1, 2], // 73
    [1, 4, 2, 2, 1, 1], // 74
    [2, 4, 1, 2, 1, 1], // 75
    [2, 2, 1, 1, 1, 4], // 76
    [4, 1, 3, 1, 1, 1], // 77
    [2, 4, 1, 1, 1, 2], // 78
    [1, 3, 4, 1, 1, 1], // 79
    [1, 1, 1, 2, 4, 2], // 80
    [1, 2, 1, 1, 4, 2], // 81
    [1, 2, 1, 2, 4, 1], // 82
    [1, 1, 4, 2, 1, 2], // 83
    [1, 2, 4, 1, 1, 2], // 84
    [1, 2, 4, 2, 1, 1], // 85
    [4, 1, 1, 2, 1, 2], // 86
    [4, 2, 1, 1, 1, 2], // 87
    [4, 2, 1, 2, 1, 1], // 88
    [2, 1, 2, 1, 4, 1], // 89
    [2, 1, 4, 1, 2, 1], // 90
    [4, 1, 2, 1, 2, 1], // 91
    [1, 1, 1, 1, 4, 3], // 92
    [1, 1, 1, 3, 4, 1], // 93
    [1, 3, 1, 1, 4, 1], // 94
    [1, 1, 4, 1, 1, 3], // 95
    [1, 1, 4, 3, 1, 1], // 96
    [4, 1, 1, 1, 1, 3], // 97
    [4, 1, 1, 3, 1, 1], // 98
    [1, 1, 3, 1, 4, 1], // 99
    [1, 1, 4, 1, 3, 1], // 100
    [3, 1, 1, 1, 4, 1], // 101
    [4, 1, 1, 1, 3, 1], // 102 (FNC1)
    [2, 1, 1, 4, 1, 2], // 103 (Start A)
    [2, 1, 1, 2, 1, 4], // 104 (Start B)
    [2, 1, 1, 2, 3, 2], // 105 (Start C)
];

/// Stop symbol (106): 7 elements `[b1, s1, b2, s2, b3, s3, b4]` summing to 13 modules.
pub const CODE128_STOP: [u8; 7] = [2, 3, 3, 1, 1, 1, 2];

pub const CODE_START_A: u8 = 103;
pub const CODE_START_B: u8 = 104;
pub const CODE_START_C: u8 = 105;
pub const CODE_FNC1: u8 = 102;
pub const CODE_FNC2: u8 = 97;
pub const CODE_FNC3: u8 = 96;
pub const CODE_SHIFT: u8 = 98;
pub const CODE_C: u8 = 99;
pub const CODE_B: u8 = 100;
pub const CODE_A: u8 = 101;

/// Compute the 4 Edge-to-Similar-Edge (E2E) distances `[b1+s1, s1+b2, b2+s2, s2+b3]`
/// for any 6-element Code 128 pattern.
#[inline]
pub const fn pattern_e2e(p: [u8; 6]) -> [u8; 4] {
    [p[0] + p[1], p[1] + p[2], p[2] + p[3], p[3] + p[4]]
}

/// Ideal 11-module reflectance pattern (`0.0 = bar`, `1.0 = space`) for symbol `0..=105`.
pub fn ideal_symbol_modules(code: u8) -> [f32; 11] {
    let p = CODE128_PATTERNS[code as usize];
    let mut out = [1.0f32; 11];
    let mut pos = 0;
    let mut is_bar = true;
    for &w in &p {
        let v = if is_bar { 0.0 } else { 1.0 };
        for _ in 0..w {
            out[pos] = v;
            pos += 1;
        }
        is_bar = !is_bar;
    }
    out
}

/// Ideal 13-module reflectance pattern for Stop symbol.
pub fn ideal_stop_modules() -> [f32; 13] {
    let mut out = [1.0f32; 13];
    let mut pos = 0;
    let mut is_bar = true;
    for &w in &CODE128_STOP {
        let v = if is_bar { 0.0 } else { 1.0 };
        for _ in 0..w {
            out[pos] = v;
            pos += 1;
        }
        is_bar = !is_bar;
    }
    out
}

/// Verify Code 128 Mod-103 checksum.
/// `codes` must contain `[start_code, data..., check_code]` (excluding Stop).
pub fn verify_code128_checksum(codes: &[u8]) -> bool {
    if codes.len() < 2 {
        return false;
    }
    let check_idx = codes.len() - 1;
    let mut sum: u32 = codes[0] as u32;
    for (i, &c) in codes[1..check_idx].iter().enumerate() {
        sum += (i as u32 + 1) * (c as u32);
    }
    (sum % 103) as u8 == codes[check_idx]
}

/// Decoded Code 128 payload along with whether it is GS1-128 (leading FNC1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedCode128 {
    pub text: String,
    pub raw_bytes: Vec<u8>,
    pub is_gs1: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CodeSet {
    A,
    B,
    C,
}

/// Decode a validated slice of Code 128 symbol values `[start, data..., checksum]` into bytes/text.
/// Embedded FNC1 separators in GS1-128 are represented as ASCII GS (`0x1D`) in `raw_bytes` and `text`.
pub fn decode_code128_symbols(codes: &[u8]) -> Option<DecodedCode128> {
    if codes.len() < 2 || !verify_code128_checksum(codes) {
        return None;
    }
    let mut set = match codes[0] {
        CODE_START_A => CodeSet::A,
        CODE_START_B => CodeSet::B,
        CODE_START_C => CodeSet::C,
        _ => return None,
    };

    let data = &codes[1..codes.len() - 1];
    let mut is_gs1 = false;
    let mut raw = Vec::with_capacity(data.len() * 2);
    let mut shift_once = false;
    // ISO/IEC 15417 FNC4 extended Latin-1 (+128) state:
    // Single FNC4 shifts next char; two consecutive FNC4s toggle permanent latch.
    let mut fnc4_latch = false;
    let mut fnc4_shift = false;
    let mut prev_was_fnc4 = false;

    for (idx, &code) in data.iter().enumerate() {
        if idx == 0 && code == CODE_FNC1 {
            is_gs1 = true;
            continue;
        }
        let active_set = if shift_once {
            shift_once = false;
            match set {
                CodeSet::A => CodeSet::B,
                CodeSet::B => CodeSet::A,
                CodeSet::C => CodeSet::C,
            }
        } else {
            set
        };

        let emit_byte = |b: u8,
                         raw: &mut Vec<u8>,
                         fnc4_latch: bool,
                         fnc4_shift: &mut bool,
                         prev_was_fnc4: &mut bool| {
            let ext = fnc4_latch ^ *fnc4_shift;
            *fnc4_shift = false;
            *prev_was_fnc4 = false;
            raw.push(if ext { b | 0x80 } else { b });
        };

        let handle_fnc4 = |fnc4_latch: &mut bool, fnc4_shift: &mut bool, prev_was_fnc4: &mut bool| {
            if *prev_was_fnc4 {
                *fnc4_latch = !*fnc4_latch;
                *fnc4_shift = false;
                *prev_was_fnc4 = false;
            } else {
                *fnc4_shift = true;
                *prev_was_fnc4 = true;
            }
        };

        match active_set {
            CodeSet::A => match code {
                0..=63 => emit_byte(code + 32, &mut raw, fnc4_latch, &mut fnc4_shift, &mut prev_was_fnc4),
                64..=95 => emit_byte(code - 64, &mut raw, fnc4_latch, &mut fnc4_shift, &mut prev_was_fnc4),
                CODE_FNC3 | CODE_FNC2 => {
                    prev_was_fnc4 = false;
                }
                CODE_A => handle_fnc4(&mut fnc4_latch, &mut fnc4_shift, &mut prev_was_fnc4),
                CODE_SHIFT => {
                    shift_once = true;
                    prev_was_fnc4 = false;
                }
                CODE_C => {
                    set = CodeSet::C;
                    prev_was_fnc4 = false;
                }
                CODE_B => {
                    set = CodeSet::B;
                    prev_was_fnc4 = false;
                }
                CODE_FNC1 => {
                    prev_was_fnc4 = false;
                    if is_gs1 {
                        raw.push(0x1D);
                    }
                }
                _ => return None,
            },
            CodeSet::B => match code {
                0..=95 => emit_byte(code + 32, &mut raw, fnc4_latch, &mut fnc4_shift, &mut prev_was_fnc4),
                CODE_FNC3 | CODE_FNC2 => {
                    prev_was_fnc4 = false;
                }
                CODE_B => handle_fnc4(&mut fnc4_latch, &mut fnc4_shift, &mut prev_was_fnc4),
                CODE_SHIFT => {
                    shift_once = true;
                    prev_was_fnc4 = false;
                }
                CODE_C => {
                    set = CodeSet::C;
                    prev_was_fnc4 = false;
                }
                CODE_A => {
                    set = CodeSet::A;
                    prev_was_fnc4 = false;
                }
                CODE_FNC1 => {
                    prev_was_fnc4 = false;
                    if is_gs1 {
                        raw.push(0x1D);
                    }
                }
                _ => return None,
            },
            CodeSet::C => match code {
                0..=99 => {
                    prev_was_fnc4 = false;
                    raw.push(b'0' + (code / 10));
                    raw.push(b'0' + (code % 10));
                }
                CODE_B => {
                    set = CodeSet::B;
                    prev_was_fnc4 = false;
                }
                CODE_A => {
                    set = CodeSet::A;
                    prev_was_fnc4 = false;
                }
                CODE_FNC1 => {
                    prev_was_fnc4 = false;
                    if is_gs1 {
                        raw.push(0x1D);
                    }
                }
                _ => return None,
            },
        }
    }

    if raw.is_empty() {
        return None;
    }

    // Code 128 extended bytes (>= 0x80 via FNC4) use ISO-8859-1 (Latin-1) per ISO/IEC 15417
    let text: String = raw.iter().map(|&b| b as char).collect();
    Some(DecodedCode128 {
        text,
        raw_bytes: raw,
        is_gs1,
    })
}

/// Encode ASCII text into a Code 128 (or GS1-128 if `gs1 = true`, where `\x1D` emits FNC1)
/// module bitstream (`1 = bar, 0 = space`) with 10-module quiet zones.
pub fn encode_code128(payload: &str, gs1: bool) -> Result<Vec<u8>, &'static str> {
    let bytes = payload.as_bytes();
    if bytes.is_empty() {
        return Err("Code 128 payload cannot be empty");
    }

    // Choose Code C start if >= 4 leading digits, else Code B.
    let leading_digits = bytes.iter().take_while(|b| b.is_ascii_digit()).count();
    let mut set = if leading_digits >= 4 {
        CodeSet::C
    } else {
        CodeSet::B
    };

    let mut codes = Vec::with_capacity(bytes.len() + 4);
    codes.push(match set {
        CodeSet::A => CODE_START_A,
        CodeSet::B => CODE_START_B,
        CodeSet::C => CODE_START_C,
    });
    if gs1 {
        codes.push(CODE_FNC1);
    }

    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if gs1 && b == 0x1D {
            codes.push(CODE_FNC1);
            i += 1;
            continue;
        }
        // Switch to Code C if >= 4 consecutive digits ahead
        let run_digits = bytes[i..].iter().take_while(|c| c.is_ascii_digit()).count();
        if set == CodeSet::B && run_digits >= 4 {
            if run_digits % 2 == 1 {
                // Emit one digit in Code B first so remaining digit run is even
                codes.push(b - 32);
                i += 1;
            }
            codes.push(CODE_C);
            set = CodeSet::C;
            continue;
        }
        if set == CodeSet::C {
            if run_digits >= 2 {
                let val = (bytes[i] - b'0') * 10 + (bytes[i + 1] - b'0');
                codes.push(val);
                i += 2;
                continue;
            } else {
                codes.push(CODE_B);
                set = CodeSet::B;
            }
        }

        if (32..=127).contains(&b) {
            codes.push(b - 32);
            i += 1;
        } else {
            return Err("Code 128 encoder currently supports printable ASCII (0x20..=0x7F) and GS (0x1D)");
        }
    }

    // Append Mod-103 checksum
    let mut sum: u32 = codes[0] as u32;
    for (pos, &c) in codes[1..].iter().enumerate() {
        sum += (pos as u32 + 1) * (c as u32);
    }
    codes.push((sum % 103) as u8);

    // Emit modules
    let mut modules = Vec::with_capacity(codes.len() * 11 + 33);
    modules.extend(core::iter::repeat_n(0u8, 10));
    for &c in &codes {
        let pat = CODE128_PATTERNS[c as usize];
        let mut is_bar = true;
        for &w in &pat {
            let bit = if is_bar { 1 } else { 0 };
            modules.extend(core::iter::repeat_n(bit, w as usize));
            is_bar = !is_bar;
        }
    }
    let mut is_bar = true;
    for &w in &CODE128_STOP {
        let bit = if is_bar { 1 } else { 0 };
        modules.extend(core::iter::repeat_n(bit, w as usize));
        is_bar = !is_bar;
    }
    modules.extend(core::iter::repeat_n(0u8, 10));
    Ok(modules)
}
