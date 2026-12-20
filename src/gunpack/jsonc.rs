//! Streaming JSONC stripper (line/block comments and trailing commas) for gunpack configs.

use serde::de::DeserializeOwned;

use super::GunPackError;

/// Strips `//` line comments, `/* */` block comments, and trailing commas before `}` / `]`
/// while preserving string literals and newline counts for accurate error diagnostics.
pub fn strip_jsonc(input: &str) -> Result<String, GunPackError> {
    let input = input.strip_prefix('\u{feff}').unwrap_or(input);
    let no_comments = strip_comments(input)?;
    Ok(strip_trailing_commas(&no_comments))
}

/// Strips JSONC comments and trailing commas, then deserializes via `serde_json`.
///
/// Parses through `serde_json::Value` first so duplicate object keys follow Gson's
/// last-value-wins semantics (used by upstream TaCZ gunpacks such as `m95_data.json`).
pub fn from_jsonc_str<T: DeserializeOwned>(input: &str) -> Result<T, GunPackError> {
    let cleaned = strip_jsonc(input)?;
    let value: serde_json::Value = serde_json::from_str(&cleaned)?;
    Ok(serde_json::from_value(value)?)
}

fn strip_comments(input: &str) -> Result<String, GunPackError> {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    let mut in_string = false;
    let mut escaped = false;

    while let Some(c) = chars.next() {
        if in_string {
            out.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_string = false;
            }
            continue;
        }

        if c == '"' {
            in_string = true;
            out.push(c);
            continue;
        }

        if c == '/' {
            match chars.peek().copied() {
                Some('/') => {
                    chars.next();
                    for ch in chars.by_ref() {
                        if ch == '\n' {
                            out.push('\n');
                            break;
                        }
                    }
                    continue;
                }
                Some('*') => {
                    chars.next();
                    let mut closed = false;
                    while let Some(ch) = chars.next() {
                        if ch == '\n' {
                            out.push('\n');
                        } else if ch == '*' && chars.peek() == Some(&'/') {
                            chars.next();
                            closed = true;
                            break;
                        }
                    }
                    if !closed {
                        return Err(GunPackError::JsoncError(
                            "unterminated block comment '/*'".to_owned(),
                        ));
                    }
                    continue;
                }
                _ => {}
            }
        }

        out.push(c);
    }

    Ok(out)
}

fn strip_trailing_commas(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut in_string = false;
    let mut escaped = false;
    let mut i = 0;

    while i < bytes.len() {
        let Some(ch) = input[i..].chars().next() else {
            break;
        };
        let ch_len = ch.len_utf8();

        if in_string {
            out.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            i += ch_len;
            continue;
        }

        if ch == '"' {
            in_string = true;
            out.push(ch);
            i += ch_len;
            continue;
        }

        if ch == ',' {
            let rest = &input[i + ch_len..];
            let next_non_ws = rest.chars().find(|c| !c.is_ascii_whitespace());
            if matches!(next_non_ws, Some('}' | ']')) {
                i += ch_len;
                continue;
            }
        }

        out.push(ch);
        i += ch_len;
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn strips_line_and_block_comments_outside_strings() {
        let raw = r#"
        // leading comment
        {
            "name": "ak47", /* inline block comment */
            /* multi-line
               block comment */
            "rpm": 600 // trailing line comment
        }
        "#;
        let val: Value = from_jsonc_str(raw).unwrap();
        assert_eq!(val["name"], "ak47");
        assert_eq!(val["rpm"], 600);
    }

    #[test]
    fn preserves_comment_tokens_and_commas_inside_strings() {
        let raw = r#"
        {
            "url": "https://github.com/MCModderAnchor/TACZ",
            "note": "/* not a comment */ and // also not, }",
            "escaped": "quote \" // still string /* ok */",
            "backslash": "path\\"//comment right after string
        }
        "#;
        let val: Value = from_jsonc_str(raw).unwrap();
        assert_eq!(val["url"], "https://github.com/MCModderAnchor/TACZ");
        assert_eq!(val["note"], "/* not a comment */ and // also not, }");
        assert_eq!(val["escaped"], "quote \" // still string /* ok */");
        assert_eq!(val["backslash"], "path\\");
    }

    #[test]
    fn strips_trailing_commas_including_with_comments() {
        let raw = r#"
        {
            "modes": [
                "auto",
                "semi", // trailing comma with comment
            ],
            "nested": {
                "a": 1, /* comment between comma and brace */
            },
        }
        "#;
        let val: Value = from_jsonc_str(raw).unwrap();
        assert_eq!(val["modes"][0], "auto");
        assert_eq!(val["modes"][1], "semi");
        assert_eq!(val["nested"]["a"], 1);
    }

    #[test]
    fn strips_utf8_bom_and_rejects_unterminated_block_comment() {
        let with_bom = "\u{feff}{\"ok\": true,}";
        let val: Value = from_jsonc_str(with_bom).unwrap();
        assert_eq!(val["ok"], true);

        let broken = r#"{ "a": 1 /* unterminated }"#;
        assert!(matches!(strip_jsonc(broken), Err(GunPackError::JsoncError(_))));
    }
}
