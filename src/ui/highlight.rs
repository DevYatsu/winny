//! A small syntax highlighter for code in answers. It knows comments,
//! strings, numbers and common keywords, not any language's grammar.

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Token {
    Plain,
    Keyword,
    Text,
    Number,
    Comment,
}

const KEYWORDS: &[&str] = &[
    "as",
    "async",
    "await",
    "break",
    "case",
    "catch",
    "class",
    "const",
    "continue",
    "def",
    "do",
    "done",
    "elif",
    "else",
    "enum",
    "export",
    "false",
    "fi",
    "fn",
    "for",
    "from",
    "func",
    "function",
    "if",
    "impl",
    "import",
    "in",
    "interface",
    "let",
    "match",
    "mod",
    "mut",
    "new",
    "nil",
    "null",
    "pub",
    "return",
    "self",
    "static",
    "struct",
    "switch",
    "then",
    "this",
    "throw",
    "trait",
    "true",
    "try",
    "type",
    "use",
    "var",
    "void",
    "while",
    "yield",
];

fn line_comment(language: &str) -> &'static [&'static str] {
    match language.to_ascii_lowercase().as_str() {
        "sh" | "bash" | "zsh" | "shell" | "fish" | "python" | "py" | "ruby" | "rb" | "toml"
        | "yaml" | "yml" => &["#"],
        "sql" | "lua" | "haskell" => &["--"],
        "" | "text" | "txt" | "json" => &[],
        _ => &["//"],
    }
}

/// Splits `code` into tokens. Their texts add up to `code` again.
pub fn highlight(language: &str, code: &str) -> Vec<(Token, String)> {
    let mut out: Vec<(Token, String)> = Vec::new();
    // Without a language, nothing can be assumed about the text.
    if matches!(language, "" | "text" | "txt") {
        if !code.is_empty() {
            out.push((Token::Plain, code.to_owned()));
        }
        return out;
    }
    let comments = line_comment(language);
    let mut rest = code;
    let mut previous = None;
    while let Some(first) = rest.chars().next() {
        let starts_word = previous.is_none_or(char::is_whitespace);
        let (token, length) = if comments
            .iter()
            // `#` inside a word, as in `$#`, starts no comment.
            .any(|c| rest.starts_with(c) && (*c != "#" || starts_word))
        {
            (Token::Comment, rest.find('\n').unwrap_or(rest.len()))
        } else if let Some(end) = string_end(rest) {
            (Token::Text, end)
        } else if first.is_alphanumeric() || first == '_' {
            let end = rest
                .find(|c: char| !(c.is_alphanumeric() || c == '_'))
                .unwrap_or(rest.len());
            let word = &rest[..end];
            let token = if first.is_ascii_digit() {
                Token::Number
            } else if KEYWORDS.contains(&word) {
                Token::Keyword
            } else {
                Token::Plain
            };
            (token, end)
        } else {
            (Token::Plain, first.len_utf8())
        };
        let (piece, tail) = rest.split_at(length);
        match out.last_mut() {
            Some((last, text)) if *last == token => text.push_str(piece),
            _ => out.push((token, piece.to_owned())),
        }
        previous = piece.chars().next_back();
        rest = tail;
    }
    out
}

/// Length of the quoted string at the start of `text`, if it closes on the
/// same line. An apostrophe on its own is left alone.
fn string_end(text: &str) -> Option<usize> {
    let quote = text
        .chars()
        .next()
        .filter(|c| matches!(c, '"' | '\'' | '`'))?;
    let mut escaped = false;
    for (at, c) in text.char_indices().skip(1) {
        match c {
            '\n' => return None,
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            c if c == quote => return Some(at + 1),
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn joined(tokens: &[(Token, String)]) -> String {
        tokens.iter().map(|(_, t)| t.as_str()).collect()
    }

    #[test]
    fn tokens_add_up_to_the_source() {
        for code in [
            "let x = \"a // b\"; // note\nreturn 42",
            "fn f<'a>(s: &'a str) {}",
            "é \"unterminated\n日本 '\\'' ",
            "",
        ] {
            assert_eq!(joined(&highlight("rust", code)), code);
        }
    }

    #[test]
    fn comments_strings_numbers_and_keywords_are_told_apart() {
        let tokens = highlight("sh", "if [ $# -gt 1 ]; then echo 'hi' # greet\nfi");
        let of = |kind| {
            tokens
                .iter()
                .filter(|(t, _)| *t == kind)
                .map(|(_, s)| s.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(of(Token::Keyword), ["if", "then", "fi"]);
        assert_eq!(of(Token::Text), ["'hi'"]);
        assert_eq!(of(Token::Number), ["1"]);
        assert_eq!(of(Token::Comment), ["# greet"]);
    }

    #[test]
    fn unlabelled_code_is_left_plain() {
        assert_eq!(highlight("", "if 1"), [(Token::Plain, "if 1".to_owned())]);
    }
}
