use anyhow::{Context, Result};

pub fn minify(body: &[u8]) -> Result<Vec<u8>> {
    let input = std::str::from_utf8(body).context("CSS is not UTF-8")?;
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    let mut quote: Option<char> = None;
    let mut pending_space = false;
    let mut pending_comment = false;
    let mut last_char: Option<char> = None;
    while let Some(ch) = chars.next() {
        if let Some(q) = quote {
            out.push(ch);
            last_char = Some(ch);
            if ch == '\\' {
                if let Some(next) = chars.next() {
                    out.push(next);
                    last_char = Some(next);
                }
            } else if ch == q {
                quote = None;
            }
            continue;
        }
        // A comment separates tokens but is not whitespace: `.a/**/.b` is not `.a .b`.
        let comment = pending_comment && !pending_space && !ch.is_whitespace();
        if comment && !(ch == '/' && chars.peek() == Some(&'*')) {
            if needs_space(last_char, Some(ch)) {
                out.push_str("/**/");
                last_char = Some('/');
            }
            pending_comment = false;
        }
        if matches!(ch, '\'' | '"') {
            if pending_space && needs_space(last_char, Some(ch)) {
                out.push(' ');
            }
            pending_space = false;
            pending_comment = false;
            quote = Some(ch);
            out.push(ch);
            last_char = Some(ch);
            continue;
        }
        if ch == '/' && chars.peek() == Some(&'*') {
            chars.next();
            let mut previous = '\0';
            for next in chars.by_ref() {
                if previous == '*' && next == '/' {
                    break;
                }
                previous = next;
            }
            pending_comment = true;
            continue;
        }
        if ch.is_whitespace() {
            pending_space = true;
            continue;
        }
        if pending_space && needs_space(last_char, Some(ch)) {
            out.push(' ');
            last_char = Some(' ');
        }
        pending_space = false;
        pending_comment = false;
        if matches!(ch, '{' | '}' | ';' | ',' | '>') && last_char == Some(' ') {
            out.pop();
        }
        out.push(ch);
        last_char = Some(ch);
        if ch == '\\' {
            push_escape(&mut chars, &mut out);
        }
    }
    let trimmed_len = out.trim_end().len();
    out.truncate(trimmed_len);
    Ok(out.into_bytes())
}

/// Copies an escape such as `\:` or `\3A `, whose optional final space belongs to it.
/// The caller keeps `\` as the last character, so the escaped one never acts as a delimiter.
fn push_escape(chars: &mut std::iter::Peekable<std::str::Chars<'_>>, out: &mut String) {
    let mut digits = 0;
    while digits < 6 {
        let Some(digit) = chars.next_if(char::is_ascii_hexdigit) else {
            break;
        };
        out.push(digit);
        digits += 1;
    }
    if digits == 0 {
        out.extend(chars.next());
    } else if let Some(space) = chars.next_if(|ch| ch.is_ascii_whitespace()) {
        if space == '\r' {
            chars.next_if_eq(&'\n');
        }
        out.push(' ');
    }
}

fn needs_space(previous: Option<char>, next: Option<char>) -> bool {
    let Some(previous) = previous else {
        return false;
    };
    let Some(next) = next else {
        return false;
    };
    !matches!(previous, '{' | '}' | ':' | ';' | ',' | '>')
        && !matches!(next, '{' | '}' | ';' | ',' | '>')
}
