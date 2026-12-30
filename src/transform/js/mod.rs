use anyhow::{Context, Result};

pub fn minify(body: &[u8]) -> Result<Vec<u8>> {
    // Template literals nest through `${...}` and span lines, which needs a full
    // JavaScript parser. Whitespace inside them is data, so such files stay as they are.
    if body.contains(&b'`') {
        return Ok(body.to_vec());
    }
    let input = std::str::from_utf8(body).context("JavaScript is not UTF-8")?;
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    let mut quote: Option<char> = None;
    let mut block_comment = false;
    let mut line_comment = false;
    let mut slash_sensitive = false;
    let mut slash_line_comment_open = false;
    let mut comment_end_possible = true;
    let mut horizontal_space = false;

    while let Some(ch) = chars.next() {
        if line_comment {
            out.push(ch);
            if ch == '\n' || ch == '\r' {
                line_comment = false;
                slash_sensitive = false;
                horizontal_space = false;
            }
            continue;
        }

        if block_comment {
            out.push(ch);
            if ch == '*' && chars.peek() == Some(&'/') {
                chars.next();
                out.push('/');
                block_comment = false;
            }
            if ch == '\n' || ch == '\r' {
                slash_sensitive = false;
            }
            continue;
        }

        if let Some(active) = quote {
            out.push(ch);
            if ch == '\\' {
                if let Some(next) = chars.next() {
                    out.push(next);
                }
            } else if ch == active {
                quote = None;
            }
            continue;
        }

        // A slash can start a regular expression or a division, so the rest of its line is
        // copied without tracking strings. If a string or a comment may continue on the
        // next line, the state there is unknown and the whole file stays as it is.
        if slash_sensitive {
            out.push(ch);
            let next = chars.peek().copied();
            if ch == '\\' && matches!(next, Some('\n' | '\r')) {
                return Ok(body.to_vec());
            }
            if slash_line_comment_open {
                if ch == '*' && next == Some('/') {
                    slash_line_comment_open = false;
                }
            } else if ch == '/' && next == Some('*') {
                chars.next();
                out.push('*');
                slash_line_comment_open = true;
            }
            if ch == '\n' || ch == '\r' {
                if slash_line_comment_open && comment_end_possible {
                    if contains_comment_end(chars.clone()) {
                        return Ok(body.to_vec());
                    }
                    comment_end_possible = false;
                }
                slash_line_comment_open = false;
                slash_sensitive = false;
                horizontal_space = false;
            }
            continue;
        }

        if matches!(ch, '\'' | '"') {
            if horizontal_space {
                out.push(' ');
                horizontal_space = false;
            }
            quote = Some(ch);
            out.push(ch);
            continue;
        }

        if ch == '/' {
            if horizontal_space {
                out.push(' ');
                horizontal_space = false;
            }
            out.push(ch);
            match chars.peek() {
                Some(&'/') => {
                    chars.next();
                    out.push('/');
                    line_comment = true;
                }
                Some(&'*') => {
                    chars.next();
                    out.push('*');
                    block_comment = true;
                }
                _ => slash_sensitive = true,
            }
            continue;
        }

        if matches!(ch, ' ' | '\t' | '\u{000b}' | '\u{000c}') {
            horizontal_space = true;
            continue;
        }

        if ch == '\r' || ch == '\n' {
            horizontal_space = false;
            slash_sensitive = false;
            out.push(ch);
            continue;
        }

        if horizontal_space {
            out.push(' ');
            horizontal_space = false;
        }
        out.push(ch);
    }

    let trimmed_len = out.trim_end_matches([' ', '\t']).len();
    out.truncate(trimmed_len);
    Ok(out.into_bytes())
}

fn contains_comment_end(chars: impl Iterator<Item = char>) -> bool {
    let mut previous = '\0';
    for ch in chars {
        if previous == '*' && ch == '/' {
            return true;
        }
        previous = ch;
    }
    false
}

#[cfg(test)]
include!("tests.rs");
