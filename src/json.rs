pub fn quote(value: &str) -> String {
    let mut output = String::with_capacity(value.len() + 2);
    output.push('"');
    for character in value.chars() {
        match character {
            '"' => output.push_str("\\\""),
            '\\' => output.push_str("\\\\"),
            '\n' => output.push_str("\\n"),
            '\r' => output.push_str("\\r"),
            '\t' => output.push_str("\\t"),
            '\u{08}' => output.push_str("\\b"),
            '\u{0c}' => output.push_str("\\f"),
            character if (character as u32) < 0x20 => {
                output.push_str(&format!("\\u{:04x}", character as u32));
            }
            character => output.push(character),
        }
    }
    output.push('"');
    output
}

pub fn optional_string(value: Option<&str>) -> String {
    match value {
        Some(value) => quote(value),
        None => "null".to_string(),
    }
}

pub fn optional_u64(value: Option<u64>) -> String {
    match value {
        Some(value) => value.to_string(),
        None => "null".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_strings_and_escapes_control_characters() {
        assert_eq!(quote("simples"), "\"simples\"");
        assert_eq!(quote("a\"b\\c\n\t\r"), "\"a\\\"b\\\\c\\n\\t\\r\"");
        assert_eq!(quote("\u{01}"), "\"\\u0001\"");
        assert_eq!(optional_string(None), "null");
        assert_eq!(optional_string(Some("x")), "\"x\"");
        assert_eq!(optional_u64(Some(3)), "3");
        assert_eq!(optional_u64(None), "null");
    }
}
