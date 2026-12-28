#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TemplatePart {
    Literal(String),
    Placeholder,
}

/// Parse a builtin format template: `{}` is a placeholder, `{{` and `}}` are
/// literal braces, and any other or unmatched brace is an error.
pub fn parse_template(template: &str) -> Result<Vec<TemplatePart>, String> {
    let bytes = template.as_bytes();
    let mut parts = Vec::new();
    let mut literal = String::new();
    let mut index = 0usize;
    while index < bytes.len() {
        let byte = bytes[index];
        if byte == b'{' {
            match bytes.get(index + 1).copied() {
                Some(b'{') => {
                    literal.push('{');
                    index += 2;
                }
                Some(b'}') => {
                    if !literal.is_empty() {
                        parts.push(TemplatePart::Literal(std::mem::take(&mut literal)));
                    }
                    parts.push(TemplatePart::Placeholder);
                    index += 2;
                }
                _ => {
                    return Err(
                        "invalid `{` brace in format template; use `{}` or `{{`".to_string(),
                    );
                }
            }
        } else if byte == b'}' {
            if bytes.get(index + 1).copied() == Some(b'}') {
                literal.push('}');
                index += 2;
            } else {
                return Err("unmatched `}` brace in format template".to_string());
            }
        } else {
            // Copy one UTF-8 scalar (or raw byte) verbatim.
            let start = index;
            index += 1;
            while index < bytes.len() && (bytes[index] & 0xC0) == 0x80 {
                index += 1;
            }
            literal.push_str(&template[start..index]);
        }
    }
    if !literal.is_empty() {
        parts.push(TemplatePart::Literal(literal));
    }
    Ok(parts)
}
