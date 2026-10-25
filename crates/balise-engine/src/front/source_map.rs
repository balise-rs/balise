//! A position in a module the front end's dev server transformed, followed back to its
//! source through the source map inlined at its end.

use balise_core::json::{self, Value};

/// The line and column, from 1, in the source of the position `line`:`column` (from 1) of
/// `module`, the code the dev server serves. `None` without an inline source map, or a
/// mapping for that line.
pub fn original(module: &str, line: usize, column: usize) -> Option<(usize, usize)> {
    const MARK: &str = "sourceMappingURL=data:application/json;";
    let at = module.rfind(MARK)?;
    let data = &module[at + MARK.len()..];
    let data = data.strip_prefix("charset=utf-8;").unwrap_or(data);
    let encoded = data.strip_prefix("base64,")?;
    let encoded = encoded.split(|c: char| c.is_whitespace()).next()?;
    let map = json::parse(&base64(encoded)?).ok()?;
    let Some(Value::String(mappings)) = field(&map, "mappings") else {
        return None;
    };
    find(mappings, line.checked_sub(1)?, column.saturating_sub(1))
        .map(|(line, column)| (line + 1, column + 1))
}

fn field<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    match value {
        Value::Object(fields) => fields.iter().find(|(k, _)| k == key).map(|(_, v)| v),
        _ => None,
    }
}

/// The source line and column, from 0, the last segment of generated line `line` at or
/// before `column` maps to.
fn find(mappings: &str, line: usize, column: usize) -> Option<(usize, usize)> {
    // Every field but the generated column runs on from line to line.
    let (mut source_line, mut source_column) = (0i64, 0i64);
    for (index, segments) in mappings.split(';').enumerate() {
        let mut generated = 0i64;
        let mut best = None;
        for segment in segments.split(',').filter(|s| !s.is_empty()) {
            let fields = vlq(segment)?;
            generated += fields[0];
            if fields.len() >= 4 {
                source_line += fields[2];
                source_column += fields[3];
                if index == line && generated <= column as i64 {
                    best = Some((source_line, source_column));
                }
            }
        }
        if index == line {
            let (line, column) = best?;
            return Some((usize::try_from(line).ok()?, usize::try_from(column).ok()?));
        }
    }
    None
}

/// The numbers of a segment, in base64 VLQ.
fn vlq(segment: &str) -> Option<Vec<i64>> {
    let mut numbers = Vec::new();
    let (mut value, mut shift) = (0i64, 0);
    for c in segment.bytes() {
        let digit = i64::from(sextet(c)?);
        value += (digit & 31) << shift;
        if digit & 32 != 0 {
            shift += 5;
            continue;
        }
        numbers.push(match value & 1 {
            1 => -(value >> 1),
            _ => value >> 1,
        });
        (value, shift) = (0, 0);
    }
    (!numbers.is_empty()).then_some(numbers)
}

fn sextet(c: u8) -> Option<u8> {
    match c {
        b'A'..=b'Z' => Some(c - b'A'),
        b'a'..=b'z' => Some(c - b'a' + 26),
        b'0'..=b'9' => Some(c - b'0' + 52),
        b'+' | b'-' => Some(62),
        b'/' | b'_' => Some(63),
        _ => None,
    }
}

fn base64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut bits, mut count) = (0u32, 0);
    for c in text.bytes().filter(|c| *c != b'=') {
        bits = (bits << 6) | u32::from(sextet(c)?);
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push((bits >> count) as u8);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_read_from_vlq() {
        assert_eq!(vlq("AAAA"), Some(vec![0, 0, 0, 0]));
        assert_eq!(vlq("AACA"), Some(vec![0, 0, 1, 0]));
        assert_eq!(vlq("D"), Some(vec![-1]));
        assert_eq!(vlq("gB"), Some(vec![16]));
    }

    #[test]
    fn base64_is_decoded() {
        assert_eq!(base64("aGVsbG8=").unwrap(), b"hello");
        assert_eq!(base64("e30").unwrap(), b"{}");
    }

    #[test]
    fn a_position_is_followed_back_to_its_source() {
        // Generated line 1 is source line 1; line 2 is line 2, and from its column 5, line 4
        // column 3.
        let map = r#"{"version":3,"sources":["a.tsx"],"mappings":"AAAA;AACA,IAEE"}"#;
        let encoded = encode(map.as_bytes());
        let module =
            format!("x;\nfoo(bar);\n//# sourceMappingURL=data:application/json;base64,{encoded}\n");
        assert_eq!(original(&module, 1, 1), Some((1, 1)));
        assert_eq!(original(&module, 2, 2), Some((2, 1)));
        assert_eq!(original(&module, 2, 6), Some((4, 3)));
        assert_eq!(original(&module, 9, 1), None);
        assert_eq!(original("x;", 1, 1), None);
    }

    fn encode(bytes: &[u8]) -> String {
        const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for chunk in bytes.chunks(3) {
            let n =
                chunk.iter().fold(0u32, |n, b| (n << 8) | u32::from(*b)) << (8 * (3 - chunk.len()));
            for i in 0..=chunk.len() {
                out.push(ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char);
            }
        }
        out
    }
}
