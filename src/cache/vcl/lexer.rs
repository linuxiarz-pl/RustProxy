const MAX_VCL_BYTES: usize = 256 * 1024;

const MAX_VCL_PARSE_DEPTH: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
enum VclToken {
    Ident(String),
    Str(String),
    Num(String),
    Sym(&'static str),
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
            while index < bytes.len() && bytes[index] != b'\n' {
                index += 1;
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
