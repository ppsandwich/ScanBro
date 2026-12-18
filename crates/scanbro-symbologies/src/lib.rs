//! Ground-truth 1D barcode symbology specifications, encoders, checksums, and GS1 AI parser.

pub mod codabar;
pub mod code128;
pub mod code39;
pub mod code93;
pub mod ean_upc;
pub mod gs1;
pub mod itf;

use scanbro_types::Symbology;

/// Encode a payload for any supported 1D symbology into a module bitstream (`1 = bar, 0 = space`)
/// including quiet zones. Useful for tests, deformable templates, and synthetic benchmarking.
pub fn encode_symbology(symbology: Symbology, payload: &str) -> Result<Vec<u8>, &'static str> {
    match symbology {
        Symbology::Ean13 => ean_upc::encode_ean13(payload),
        Symbology::Ean8 => ean_upc::encode_ean8(payload),
        Symbology::UpcA => ean_upc::encode_upca(payload),
        Symbology::UpcE => ean_upc::encode_upce(payload),
        Symbology::Code128 => code128::encode_code128(payload, false),
        Symbology::Gs1128 => code128::encode_code128(payload, true),
        Symbology::Code39 => code39::encode_code39(payload, false),
        Symbology::Code93 => code93::encode_code93(payload),
        Symbology::Itf | Symbology::Itf14 => itf::encode_itf(payload),
        Symbology::Codabar => codabar::encode_codabar(payload),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn code128_table_invariants_and_e2e_uniqueness() {
        let mut seen = HashSet::new();
        let mut e2e_seen = HashSet::new();
        for (i, &p) in code128::CODE128_PATTERNS.iter().enumerate() {
            let sum: u8 = p.iter().sum();
            assert_eq!(sum, 11, "Code 128 pattern {i} must sum to 11");
            let bar_sum = p[0] + p[2] + p[4];
            assert_eq!(bar_sum % 2, 0, "Code 128 pattern {i} must have even bar sum");
            assert!(seen.insert(p), "Duplicate Code 128 pattern at {i}");
            assert!(
                e2e_seen.insert(code128::pattern_e2e(p)),
                "Duplicate E2E key at Code 128 symbol {i}"
            );
        }
        assert_eq!(code128::CODE128_STOP.iter().sum::<u8>(), 13);
    }

    #[test]
    fn code93_table_invariants() {
        let mut seen = HashSet::new();
        for (i, &p) in code93::CODE93_PATTERNS.iter().enumerate() {
            let sum: u8 = p.iter().sum();
            assert_eq!(sum, 9, "Code 93 pattern {i} must sum to 9");
            let bar_sum = p[0] + p[2] + p[4];
            assert!(
                (3..=6).contains(&bar_sum),
                "Code 93 pattern {i} bar sum out of range: {bar_sum}"
            );
            assert!(seen.insert(p), "Duplicate Code 93 pattern at {i}");
        }
    }

    #[test]
    fn code39_table_invariants() {
        let mut seen = HashSet::new();
        for (i, &mask) in code39::CODE39_PATTERNS.iter().enumerate() {
            assert_eq!(mask.count_ones(), 3, "Code 39 pattern {i} must have 3 wide elements");
            assert!(seen.insert(mask), "Duplicate Code 39 mask at {i}");
        }
    }

    #[test]
    fn itf_and_codabar_table_invariants() {
        let mut itf_seen = HashSet::new();
        for &m in &itf::ITF_PATTERNS {
            assert_eq!(m.count_ones(), 2);
            assert!(itf_seen.insert(m));
        }
        let mut cb_seen = HashSet::new();
        for &m in &codabar::CODABAR_PATTERNS {
            assert!(cb_seen.insert(m));
        }
    }

    #[test]
    fn ean13_and_upce_roundtrip() {
        let bits = ean_upc::encode_ean13("4006381333931").unwrap();
        assert_eq!(bits.len(), 11 + 95 + 11);
        let bits8 = ean_upc::encode_ean8("96385074").unwrap();
        assert_eq!(bits8.len(), 11 + 67 + 11);
        let upce_bits = ean_upc::encode_upce("04252614").unwrap();
        assert_eq!(upce_bits.len(), 11 + 51 + 11);
    }

    #[test]
    fn gs1_parser_extracts_gtin_expiry_lot() {
        let parsed = gs1::parse_gs1("01095011015300031727123110LOT42A\x1D21SN9988");
        assert_eq!(parsed.len(), 4);
        assert_eq!(parsed[0].ai, "01");
        assert_eq!(parsed[0].value, "09501101530003");
        assert_eq!(parsed[1].ai, "17");
        assert_eq!(parsed[1].value, "271231");
        assert_eq!(parsed[2].ai, "10");
        assert_eq!(parsed[2].value, "LOT42A");
        assert_eq!(parsed[3].ai, "21");
        assert_eq!(parsed[3].value, "SN9988");
    }

    #[test]
    fn code128_fnc4_latin1_shift_and_latch() {
        // Start B (104), FNC4 (100), FNC4 (100) [latch ON], 's' (83 -> 0xF3 'ó'), FNC4, FNC4 [latch OFF], 'a' (65), FNC4 [single shift], 's' (83 -> 'ó'), 'z' (90)
        let mut codes = vec![104u8, 100, 100, 83, 100, 100, 65, 100, 83, 90];
        let mut sum = codes[0] as u32;
        for (i, &c) in codes[1..].iter().enumerate() {
            sum += (i as u32 + 1) * (c as u32);
        }
        codes.push((sum % 103) as u8);
        let dec = code128::decode_code128_symbols(&codes).expect("FNC4 decode must succeed");
        assert_eq!(dec.text, "óaóz");
    }
}
