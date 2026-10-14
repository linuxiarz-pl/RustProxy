use anyhow::{Context, Result};

pub fn minify(body: &[u8]) -> Result<Vec<u8>> {
    let input = std::str::from_utf8(body).context("CSS is not UTF-8")?;
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    let mut quote: Option<char> = None;
    let mut pending_space = false;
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
        if matches!(ch, '\'' | '"') {
            if pending_space && needs_space(last_char, Some(ch)) {
                out.push(' ');
            }
            pending_space = false;
            quote = Some(ch);
            out.push(ch);
            last_char = Some(ch);
            continue;
        }
        if ch == '/' && chars.peek() == Some(&'*') {
            chars.next();
            let mut previous = '\0';
            while let Some(next) = chars.next() {
                if previous == '*' && next == '/' {
                    break;
                }
                previous = next;
            }
            pending_space = true;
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
        // A space before ':' may be a descendant combinator before a pseudo-class.
        // E.g. `.card :is(.child)` must not become `.card:is(.child)`.
        if matches!(ch, '{' | '}' | ';' | ',' | '>') && last_char == Some(' ') {
            out.pop();
        }
        out.push(ch);
        last_char = Some(ch);
    }
    let trimmed_len = out.trim_end().len();
    out.truncate(trimmed_len);
    Ok(out.into_bytes())
}

fn needs_space(previous: Option<char>, next: Option<char>) -> bool {
    let Some(previous) = previous else {
        return false;
    };
    let Some(next) = next else {
        return false;
    };
    !matches!(previous, '{' | '}' | ':' | ';' | ',' | '>')
        // A ':' can introduce a pseudo-class after a descendant combinator.
        && !matches!(next, '{' | '}' | ';' | ',' | '>')
}
