const MAX_VCL_BYTES: usize = 256 * 1024;

const MAX_VCL_PARSE_DEPTH: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
enum VclToken {
    Ident(String),
    Str(String),
    Num(String),
    Sym(&'static str),
    Directive(VclDirective),
}

/// `# @rule` and `# @block` comments carry what VCL cannot say about a graphical rule.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct VclDirective {
    block: bool,
    group: Option<String>,
    id: Option<String>,
    name: Option<String>,
    match_any: bool,
    enabled: Option<bool>,
    vhosts: Option<Vec<String>>,
}

fn vcl_directive(comment: &str, line: usize) -> Result<Option<VclDirective>> {
    let text = comment.trim();
    let Some((word, mut rest)) = text
        .split_once(char::is_whitespace)
        .or((!text.is_empty()).then_some((text, "")))
        .filter(|(word, _)| matches!(*word, "@rule" | "@block"))
    else {
        return Ok(None);
    };
    let mut directive = VclDirective {
        block: word == "@block",
        ..Default::default()
    };
    let mut seen = HashSet::new();
    loop {
        rest = rest.trim_start();
        if rest.is_empty() {
            break;
        }
        let (key, tail) = rest
            .split_once('=')
            .ok_or_else(|| anyhow::anyhow!("line {line}: {word} takes key=value settings"))?;
        let mut values = serde_json::Deserializer::from_str(tail).into_iter::<serde_json::Value>();
        let value = values
            .next()
            .and_then(std::result::Result::ok)
            .ok_or_else(|| anyhow::anyhow!("line {line}: {word} has an invalid value for {key}"))?;
        rest = &tail[values.byte_offset()..];
        ensure!(seen.insert(key), "line {line}: {word} repeats {key}");
        let invalid = || anyhow::anyhow!("line {line}: {word} does not accept {key}={value}");
        let text = || value.as_str().map(str::to_owned).ok_or_else(invalid);
        match (key, directive.block) {
            ("group", true) => directive.group = Some(text()?),
            ("id", false) => directive.id = Some(text()?),
            ("name", false) => directive.name = Some(text()?),
            ("match", false) => {
                directive.match_any = match text()?.as_str() {
                    "any" => true,
                    "all" => false,
                    _ => return Err(invalid()),
                }
            }
            ("enabled", _) => directive.enabled = Some(value.as_bool().ok_or_else(invalid)?),
            ("vhosts", _) => {
                directive.vhosts =
                    Some(serde_json::from_value(value.clone()).map_err(|_| invalid())?)
            }
            _ => return Err(invalid()),
        }
    }
    Ok(Some(directive))
}

fn vcl_tokens(source: &str) -> Result<Vec<(VclToken, usize)>> {
    let bytes = source.as_bytes();
    let mut tokens = Vec::new();
    let mut index = 0;
    let mut line = 1;
    while index < bytes.len() {
        let byte = bytes[index];
        if byte == b'\n' {
            line += 1;
            index += 1;
            continue;
        }
        if byte.is_ascii_whitespace() {
            index += 1;
            continue;
        }
        if byte == b'#' || (byte == b'/' && bytes.get(index + 1) == Some(&b'/')) {
            let start = index;
            while index < bytes.len() && bytes[index] != b'\n' {
                index += 1;
            }
            if let Some(comment) = source[start..index].strip_prefix('#') {
                if let Some(directive) = vcl_directive(comment, line)? {
                    tokens.push((VclToken::Directive(directive), line));
                }
            }
            continue;
        }
        if byte == b'/' && bytes.get(index + 1) == Some(&b'*') {
            index += 2;
            while index + 1 < bytes.len() && !(bytes[index] == b'*' && bytes[index + 1] == b'/') {
                if bytes[index] == b'\n' {
                    line += 1;
                }
                index += 1;
            }
            ensure!(
                index + 1 < bytes.len(),
                "line {line}: unterminated block comment"
            );
            index += 2;
            continue;
        }
        if byte == b'{' && bytes.get(index + 1) == Some(&b'"') {
            let start = index + 2;
            let end = source[start..]
                .find("\"}")
                .map(|offset| start + offset)
                .ok_or_else(|| anyhow::anyhow!("line {line}: unterminated long string"))?;
            line += source[start..end].matches('\n').count();
            tokens.push((VclToken::Str(source[start..end].to_owned()), line));
            index = end + 2;
            continue;
        }
        if byte == b'"' {
            index += 1;
            let string_line = line;
            let mut value = String::new();
            let mut terminated = false;
            while index < bytes.len() {
                match bytes[index] {
                    b'"' => {
                        index += 1;
                        terminated = true;
                        break;
                    }
                    b'\\'
                        if index + 1 < bytes.len()
                            && (bytes[index + 1] == b'"' || bytes[index + 1] == b'\\') =>
                    {
                        value.push(bytes[index + 1] as char);
                        index += 2;
                    }
                    _ => {
                        let ch = source[index..].chars().next().expect("valid UTF-8");
                        if ch == '\n' {
                            line += 1;
                        }
                        value.push(ch);
                        index += ch.len_utf8();
                    }
                }
            }
            ensure!(terminated, "line {string_line}: unterminated string");
            tokens.push((VclToken::Str(value), string_line));
            continue;
        }
        if byte.is_ascii_alphabetic() || byte == b'_' {
            let start = index;
            while index < bytes.len()
                && (bytes[index].is_ascii_alphanumeric()
                    || matches!(bytes[index], b'_' | b'.' | b'-' | b':'))
            {
                index += 1;
            }
            tokens.push((VclToken::Ident(source[start..index].to_owned()), line));
            continue;
        }
        if byte.is_ascii_digit() {
            let start = index;
            while index < bytes.len()
                && (bytes[index].is_ascii_alphanumeric() || bytes[index] == b'.')
            {
                index += 1;
            }
            tokens.push((VclToken::Num(source[start..index].to_owned()), line));
            continue;
        }
        let two = source.get(index..index + 2).unwrap_or("");
        let symbol = match two {
            "==" => Some("=="),
            "!=" => Some("!="),
            "!~" => Some("!~"),
            "&&" => Some("&&"),
            "||" => Some("||"),
            ">=" => Some(">="),
            "<=" => Some("<="),
            _ => None,
        };
        if let Some(symbol) = symbol {
            tokens.push((VclToken::Sym(symbol), line));
            index += 2;
            continue;
        }
        let symbol = match byte {
            b'{' => "{",
            b'}' => "}",
            b'(' => "(",
            b')' => ")",
            b';' => ";",
            b'=' => "=",
            b'~' => "~",
            b'!' => "!",
            b',' => ",",
            b'>' => ">",
            b'<' => "<",
            b'+' => "+",
            b'.' => ".",
            b'-' => "-",
            b'*' => "*",
            b'/' => "/",
            b'%' => "%",
            _ => anyhow::bail!("line {line}: unexpected character {:?}", byte as char),
        };
        tokens.push((VclToken::Sym(symbol), line));
        index += 1;
    }
    Ok(tokens)
}
