//! Makes hidden and control characters visible, so that what the user reads
//! on an approval card is what would run.

/// Characters that render as nothing, as a plain space, or reorder text.
fn is_hidden(c: char) -> bool {
    c.is_control()
        || (c.is_whitespace() && c != ' ')
        || matches!(
            c,
            '\u{00AD}' | '\u{034F}' | '\u{061C}' | '\u{115F}' | '\u{1160}' | '\u{17B4}'
                | '\u{17B5}' | '\u{180B}'..='\u{180F}' | '\u{200B}'..='\u{200F}'
                | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{2800}'
                | '\u{3164}' | '\u{FE00}'..='\u{FE0F}' | '\u{FEFF}' | '\u{FFA0}'
                | '\u{FFF0}'..='\u{FFFB}' | '\u{E0000}'..='\u{E0FFF}'
        )
}

/// Line breaks are marked and kept. Tabs get an arrow. Every other hidden
/// character is replaced by its code point.
pub fn reveal(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\n' => out.push_str("↵\n"),
            '\t' => out.push('⇥'),
            c if is_hidden(c) => out.push_str(&format!("⟨U+{:04X}⟩", u32::from(c))),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_is_unchanged() {
        assert_eq!(reveal("git commit -m 'é 日本'"), "git commit -m 'é 日本'");
    }

    #[test]
    fn hidden_and_control_characters_are_shown() {
        assert_eq!(reveal("a\nb\tc"), "a↵\nb⇥c");
        assert_eq!(reveal("rm\r\u{1b}[2K"), "rm⟨U+000D⟩⟨U+001B⟩[2K");
        assert_eq!(
            reveal("a\u{202E}b\u{200B}c\u{00A0}d\u{E0041}"),
            "a⟨U+202E⟩b⟨U+200B⟩c⟨U+00A0⟩d⟨U+E0041⟩"
        );
    }
}
