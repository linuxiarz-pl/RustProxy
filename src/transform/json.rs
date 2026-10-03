use anyhow::{Context, Result};
use serde::{de::IgnoredAny, Deserialize};

/// Validate JSON without materializing a full `serde_json::Value`, then remove
/// insignificant ASCII whitespace in one pass. This keeps peak memory close to
/// input + output instead of input + parsed tree + serialized output.
pub fn compact(body: &[u8]) -> Result<Vec<u8>> {
    let mut deserializer = serde_json::Deserializer::from_slice(body);
    IgnoredAny::deserialize(&mut deserializer).context("parse JSON")?;
    deserializer.end().context("parse JSON trailing data")?;

    let mut output = Vec::with_capacity(body.len());
    let mut in_string = false;
    let mut escaped = false;
    for &byte in body {
        if in_string {
            output.push(byte);
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                in_string = false;
            }
            continue;
        }
        if byte == b'"' {
            in_string = true;
            output.push(byte);
        } else if !matches!(byte, b' ' | b'\n' | b'\r' | b'\t') {
            output.push(byte);
        }
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compacts_without_rewriting_values_or_duplicate_keys() {
        let input = br#"{ "n": 1.2300e+02, "s": "a b\\n c", "k": 1, "k": 2 }"#;
        assert_eq!(
            compact(input).unwrap(),
            br#"{"n":1.2300e+02,"s":"a b\\n c","k":1,"k":2}"#
        );
    }

    #[test]
    fn rejects_invalid_json_instead_of_stripping_whitespace_blindly() {
        assert!(compact(br#"{"a": 1,}"#).is_err());
    }
}
