use super::*;

fn flat(blocks: &[Block]) -> String {
    blocks
        .iter()
        .map(|b| match b {
            Block::Text(spans) => spans.iter().map(|s| s.text.as_str()).collect(),
            Block::Code { language, text, .. } => format!("[{language}]{text}[/]"),
        })
        .collect::<Vec<_>>()
        .join("|")
}

#[test]
fn plain_text_is_one_block() {
    assert_eq!(flat(&parse("Hello there.")), "Hello there.");
    assert!(parse("").is_empty());
}

#[test]
fn headings_emphasis_and_inline_code_are_styled() {
    let blocks = parse("# Title\n\nUse **bold**, *soft* and `ls`.");
    let Block::Text(spans) = &blocks[0] else {
        panic!("{blocks:?}")
    };
    assert_eq!(flat(&blocks), "Title\n\nUse bold, soft and ls.");
    let style = |text: &str| spans.iter().find(|s| s.text == text).unwrap().style;
    assert_eq!(style("Title").heading, 1);
    assert!(style("bold").bold && style("soft").italic && style("ls").code);
}

#[test]
fn code_blocks_keep_their_text_and_language() {
    assert_eq!(
        flat(&parse("Run:\n\n```sh\nls -l\n  # **x**\n```\n\nDone.")),
        "Run:|[sh]ls -l\n  # **x**[/]|Done."
    );
    // An unterminated fence still shows its content.
    assert_eq!(flat(&parse("```\nrm x")), "[]rm x[/]");
}

#[test]
fn lists_and_tables_stay_readable() {
    assert_eq!(
        flat(&parse("Steps:\n\n1. one\n2. two\n    - inner")),
        "Steps:\n\n1.  one\n2.  two\n    •  inner"
    );
    assert_eq!(
        flat(&parse("| a | b |\n|---|---|\n| 1 | 2 |")),
        "[]a | b\n1 | 2[/]"
    );
}

#[test]
fn link_targets_and_html_are_never_hidden() {
    assert_eq!(
        flat(&parse("[safe](https://evil.example)")),
        "safe (https://evil.example)"
    );
    assert_eq!(flat(&parse("<https://a.example>")), "https://a.example");
    assert!(flat(&parse("a <b onclick=x>c</b>")).contains("<b onclick=x>"));
}
