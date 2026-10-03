use anyhow::{Context, Result};

/// Conservative SVG optimization. Whitespace is preserved because it can be
/// visible inside text/tspan nodes. Only XML comments outside CDATA sections are
/// removed; malformed comment/CDATA markup is left unchanged.
pub fn optimize(body: &[u8]) -> Result<Vec<u8>> {
    let input = std::str::from_utf8(body).context("SVG is not UTF-8")?;
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut cursor = 0usize;

    while cursor < bytes.len() {
        if bytes[cursor..].starts_with(b"<![CDATA[") {
            let Some(end) = find_bytes(bytes, cursor + 9, b"]]>") else {
                out.clear();
                out.push_str(input);
                return Ok(out.into_bytes());
            };
            let end = end + 3;
            out.push_str(&input[cursor..end]);
            cursor = end;
            continue;
        }
        if bytes[cursor..].starts_with(b"<!--") {
            let Some(end) = find_bytes(bytes, cursor + 4, b"-->") else {
                out.clear();
                out.push_str(input);
                return Ok(out.into_bytes());
            };
            cursor = end + 3;
            continue;
        }

        let ch = input[cursor..]
            .chars()
            .next()
            .expect("cursor is inside UTF-8 input");
        out.push(ch);
        cursor += ch.len_utf8();
    }

    Ok(out.into_bytes())
}

fn find_bytes(haystack: &[u8], start: usize, needle: &[u8]) -> Option<usize> {
    haystack
        .get(start..)?
        .windows(needle.len())
        .position(|window| window == needle)
        .map(|offset| start + offset)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_text_spacing_between_tspans() {
        let input = b"<text><tspan>A</tspan> <tspan>B</tspan></text>";
        assert_eq!(optimize(input).unwrap().as_slice(), input);
    }

    #[test]
    fn removes_comments_without_touching_cdata() {
        let input = b"<svg><!--drop--><![CDATA[<!--keep-->]]><path/></svg>";
        assert_eq!(
            optimize(input).unwrap(),
            b"<svg><![CDATA[<!--keep-->]]><path/></svg>"
        );
    }
}
