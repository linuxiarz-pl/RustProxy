use anyhow::{Context, Result};

/// Elements whose content is text for the HTML parser: nothing inside them is a comment.
const TEXT_ELEMENTS: [&str; 8] = [
    "script", "style", "textarea", "title", "xmp", "iframe", "noembed", "noframes",
];

/// First words of comments that frameworks, edge servers or crawlers read.
const MARKER_WORDS: [&str; 10] = [
    "ko",
    "esi",
    "teleport",
    "qv",
    "lit-part",
    "lit-node",
    "mfunc",
    "mclude",
    "noindex",
    "googleoff:",
];
const MARKER_PREFIXES: [&str; 6] = ["blazor:", "bl:", "bindings=", "googleon:", "__", "wp:"];

/// Removes ordinary comments and copies everything else.
///
/// The scan is linear: every construct is copied once, and one that never ends takes the rest
/// of the document with it, as in the HTML parser.
pub fn minify(body: &[u8]) -> Result<Vec<u8>> {
    let input = std::str::from_utf8(body).context("HTML is not UTF-8")?;
    let bytes = input.as_bytes();
    let last_cdata_end = input.rfind("]]>");
    let mut out = Vec::with_capacity(bytes.len());
    let mut cursor = 0usize;
    let mut preformatted = false;

    while let Some(offset) = bytes[cursor..].iter().position(|byte| *byte == b'<') {
        let start = cursor + offset;
        out.extend_from_slice(&bytes[cursor..start]);
        let rest = &bytes[start..];

        if rest.starts_with(b"<!--") {
            let Some((content_end, end)) = find_comment_end(bytes, start) else {
                return Ok(body.to_vec());
            };
            let content = &input[(start + 4).min(content_end)..content_end];
            if preformatted || keeps_comment(content) {
                out.extend_from_slice(&bytes[start..end]);
            }
            cursor = end;
            continue;
        }

        let end = match rest.get(1) {
            Some(b'!') if rest.starts_with(b"<![CDATA[") && last_cdata_end > Some(start) => {
                find_bytes(bytes, start, b"]]>").map(|end| end + 3)
            }
            Some(b'!' | b'?') => find_bytes(bytes, start, b">").map(|end| end + 1),
            Some(b'/') if rest.get(2).is_some_and(u8::is_ascii_alphabetic) => {
                find_tag_end(bytes, start + 2)
            }
            Some(b'/') => find_bytes(bytes, start, b">").map(|end| end + 1),
            Some(byte) if byte.is_ascii_alphabetic() => find_tag_end(bytes, start + 1),
            _ => {
                out.push(b'<');
                cursor = start + 1;
                continue;
            }
        };
        let Some(end) = end else {
            out.extend_from_slice(rest);
            return Ok(out);
        };
        out.extend_from_slice(&bytes[start..end]);
        cursor = end;

        let tag = &input[start..end];
        let name = tag_name(tag);
        if name.eq_ignore_ascii_case("pre") {
            preformatted = true;
        } else if name.eq_ignore_ascii_case("/pre") {
            preformatted = false;
        } else if !tag.ends_with("/>")
            && TEXT_ELEMENTS
                .iter()
                .any(|element| name.eq_ignore_ascii_case(element))
        {
            let Some(content_end) = find_text_end(bytes, end, name.as_bytes()) else {
                out.extend_from_slice(&bytes[end..]);
                return Ok(out);
            };
            let content = &bytes[end..content_end];
            // `<!-- <script>` inside a script changes where the script ends.
            if name.eq_ignore_ascii_case("script")
                && find_bytes(content, 0, b"<!--")
                    .is_some_and(|comment| contains_script_tag(&content[comment..]))
            {
                return Ok(body.to_vec());
            }
            out.extend_from_slice(content);
            cursor = content_end;
        }
    }
    out.extend_from_slice(&bytes[cursor..]);
    Ok(out)
}

/// Comments that carry meaning stay: conditional comments, framework and template markers
/// (React, Vue, Svelte, Angular, Knockout, Lit, Blazor), ESI, SSI and crawler directives.
/// Markers without a known name have no spaces at all or start with a symbol.
fn keeps_comment(content: &str) -> bool {
    let text = content.trim_matches(|ch: char| ch.is_ascii_whitespace());
    if text.is_empty() || !content.bytes().any(|byte| byte.is_ascii_whitespace()) {
        return true;
    }
    if text.starts_with(['[', ']', '$', '#', '!', '?', '&', '@']) {
        return true;
    }
    let text = text.strip_prefix('/').unwrap_or(text);
    let word = text
        .split(|ch: char| ch.is_ascii_whitespace())
        .next()
        .unwrap_or_default();
    MARKER_WORDS
        .iter()
        .any(|marker| word.eq_ignore_ascii_case(marker))
        || MARKER_PREFIXES.iter().any(|prefix| {
            word.get(..prefix.len())
                .is_some_and(|start| start.eq_ignore_ascii_case(prefix))
        })
}

/// Returns the end of the comment text and the end of the comment that starts at `start`.
fn find_comment_end(bytes: &[u8], start: usize) -> Option<(usize, usize)> {
    // `<!-->` and `<!--->` are complete, empty comments.
    let mut cursor = start + 2;
    loop {
        let dashes = find_bytes(bytes, cursor, b"--")?;
        let after = &bytes[dashes + 2..];
        if after.starts_with(b">") {
            return Some((dashes, dashes + 3));
        }
        if dashes >= start + 4 && after.starts_with(b"!>") {
            return Some((dashes, dashes + 4));
        }
        cursor = dashes + 1;
    }
}

fn find_bytes(haystack: &[u8], start: usize, needle: &[u8]) -> Option<usize> {
    haystack
        .get(start..)?
        .windows(needle.len())
        .position(|window| window == needle)
        .map(|offset| start + offset)
}

/// Returns the position after `>`. Only a quote that opens an attribute value hides a `>`.
fn find_tag_end(bytes: &[u8], mut cursor: usize) -> Option<usize> {
    while cursor < bytes.len() {
        match bytes[cursor] {
            b'>' => return Some(cursor + 1),
            b'=' => {
                cursor += 1;
                while bytes.get(cursor).is_some_and(u8::is_ascii_whitespace) {
                    cursor += 1;
                }
                if let Some(quote @ (b'"' | b'\'')) = bytes.get(cursor) {
                    cursor = find_bytes(bytes, cursor + 1, &[*quote])? + 1;
                }
            }
            _ => cursor += 1,
        }
    }
    None
}

/// Name after `<`, with the leading `/` of a closing tag.
fn tag_name(tag: &str) -> &str {
    let inner = &tag[1..];
    let closing = usize::from(inner.starts_with('/'));
    let end = inner[closing..]
        .find(|ch: char| ch.is_ascii_whitespace() || matches!(ch, '/' | '>'))
        .map_or(inner.len(), |end| closing + end);
    &inner[..end]
}

/// Position of the closing tag `</name` of a text element.
fn find_text_end(bytes: &[u8], start: usize, name: &[u8]) -> Option<usize> {
    let mut cursor = start;
    loop {
        let candidate = find_bytes(bytes, cursor, b"</")?;
        let after = &bytes[candidate + 2..];
        if starts_with_name(after, name) {
            return Some(candidate);
        }
        cursor = candidate + 2;
    }
}

fn contains_script_tag(content: &[u8]) -> bool {
    content
        .iter()
        .enumerate()
        .any(|(index, byte)| *byte == b'<' && starts_with_name(&content[index + 1..], b"script"))
}

fn starts_with_name(bytes: &[u8], name: &[u8]) -> bool {
    bytes
        .get(..name.len())
        .is_some_and(|start| start.eq_ignore_ascii_case(name))
        && bytes
            .get(name.len())
            .is_none_or(|byte| byte.is_ascii_whitespace() || matches!(byte, b'/' | b'>'))
}

#[cfg(test)]
include!("tests.rs");
