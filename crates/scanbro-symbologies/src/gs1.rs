//! Offline GS1 Application Identifier (AI) parser for GS1-128 payloads.

use scanbro_types::Gs1Element;

struct AiSpec {
    prefix: &'static str,
    label: &'static str,
    /// `Some(n)` for fixed-length value, `None` for variable-length (FNC1 / GS `0x1D` terminated).
    fixed_len: Option<usize>,
    /// Maximum value length for variable-length AIs.
    max_len: usize,
}

const AI_TABLE: &[AiSpec] = &[
    AiSpec { prefix: "00", label: "SSCC", fixed_len: Some(18), max_len: 18 },
    AiSpec { prefix: "01", label: "GTIN", fixed_len: Some(14), max_len: 14 },
    AiSpec { prefix: "02", label: "Content GTIN", fixed_len: Some(14), max_len: 14 },
    AiSpec { prefix: "10", label: "Batch / Lot", fixed_len: None, max_len: 20 },
    AiSpec { prefix: "11", label: "Production Date", fixed_len: Some(6), max_len: 6 },
    AiSpec { prefix: "12", label: "Due Date", fixed_len: Some(6), max_len: 6 },
    AiSpec { prefix: "13", label: "Packaging Date", fixed_len: Some(6), max_len: 6 },
    AiSpec { prefix: "15", label: "Best Before Date", fixed_len: Some(6), max_len: 6 },
    AiSpec { prefix: "16", label: "Sell By Date", fixed_len: Some(6), max_len: 6 },
    AiSpec { prefix: "17", label: "Expiration Date", fixed_len: Some(6), max_len: 6 },
    AiSpec { prefix: "20", label: "Internal Variant", fixed_len: Some(2), max_len: 2 },
    AiSpec { prefix: "21", label: "Serial Number", fixed_len: None, max_len: 20 },
    AiSpec { prefix: "22", label: "Consumer Product Variant", fixed_len: None, max_len: 20 },
    AiSpec { prefix: "30", label: "Variable Count", fixed_len: None, max_len: 8 },
    AiSpec { prefix: "37", label: "Count of Trade Items", fixed_len: None, max_len: 8 },
    AiSpec { prefix: "240", label: "Additional Product ID", fixed_len: None, max_len: 30 },
    AiSpec { prefix: "241", label: "Customer Part Number", fixed_len: None, max_len: 30 },
    AiSpec { prefix: "400", label: "Customer PO Number", fixed_len: None, max_len: 30 },
    AiSpec { prefix: "401", label: "GINC", fixed_len: None, max_len: 30 },
    AiSpec { prefix: "402", label: "GSIN", fixed_len: Some(17), max_len: 17 },
    AiSpec { prefix: "410", label: "Ship-to GLN", fixed_len: Some(13), max_len: 13 },
    AiSpec { prefix: "414", label: "Physical Location GLN", fixed_len: Some(13), max_len: 13 },
    AiSpec { prefix: "420", label: "Ship-to Postal Code", fixed_len: None, max_len: 20 },
];

/// Parse a GS1-128 element string (with ASCII GS `0x1D` separating variable-length AIs).
pub fn parse_gs1(input: &str) -> Vec<Gs1Element> {
    let mut elements = Vec::new();
    let bytes = input.as_bytes();
    let mut pos = 0;

    while pos < bytes.len() {
        if bytes[pos] == 0x1D {
            pos += 1;
            continue;
        }
        let rem = &input[pos..];

        // Handle 4-digit weight/measure AIs (310n..369n -> fixed 6-digit value)
        if rem.len() >= 10
            && rem.as_bytes()[0] == b'3'
            && (b'1'..=b'6').contains(&rem.as_bytes()[1])
            && rem.as_bytes()[2].is_ascii_digit()
            && rem.as_bytes()[3].is_ascii_digit()
        {
            let ai = &rem[..4];
            let val = &rem[4..10];
            let label = match &ai[..3] {
                "310" => "Net Weight (kg)",
                "320" => "Net Weight (lb)",
                "330" => "Logistic Weight (kg)",
                _ => "Measure",
            };
            elements.push(Gs1Element {
                ai: ai.to_string(),
                label: label.to_string(),
                value: val.to_string(),
            });
            pos += 10;
            continue;
        }

        let matched = AI_TABLE.iter().find(|spec| rem.starts_with(spec.prefix));
        let Some(spec) = matched else {
            break;
        };

        pos += spec.prefix.len();
        if let Some(flen) = spec.fixed_len {
            if pos + flen > bytes.len() {
                break;
            }
            let val = &input[pos..pos + flen];
            elements.push(Gs1Element {
                ai: spec.prefix.to_string(),
                label: spec.label.to_string(),
                value: val.to_string(),
            });
            pos += flen;
        } else {
            let start = pos;
            while pos < bytes.len() && bytes[pos] != 0x1D && (pos - start) < spec.max_len {
                pos += 1;
            }
            let val = &input[start..pos];
            elements.push(Gs1Element {
                ai: spec.prefix.to_string(),
                label: spec.label.to_string(),
                value: val.to_string(),
            });
            if pos < bytes.len() && bytes[pos] == 0x1D {
                pos += 1;
            }
        }
    }

    elements
}

/// Format parsed GS1 elements as human-readable `(01)...(17)...(10)...` string.
pub fn format_gs1_human_readable(elements: &[Gs1Element]) -> String {
    let mut out = String::new();
    for el in elements {
        out.push('(');
        out.push_str(&el.ai);
        out.push(')');
        out.push_str(&el.value);
    }
    out
}
