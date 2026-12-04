//! The buttons a model may put under or inside its reply.
//!
//! The model picks from a fixed list. Whatever a button copies or opens must
//! be readable in the reply, so a button cannot smuggle anything past the
//! user.

use serde_json::{Value, json};
use url::Url;

use super::llm::ToolSpec;
use super::markdown::{self, Block};

pub const SET_BUTTONS: &str = "set_buttons";

/// Buttons the model may add beside Close, so that the row stays short.
const MAX_FOOTER: usize = 2;
const MAX_LABEL: usize = 14;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Choice {
    /// Copy the whole reply.
    CopyReply,
    /// Copy the code block with this index, from a button under the block.
    CopyCode { block: usize, code: String },
    /// Copy a value shown in the reply.
    CopyText { label: String, text: String },
    /// Open a link shown in the reply.
    OpenLink { url: String, host: String },
}

pub fn spec() -> ToolSpec {
    ToolSpec {
        name: SET_BUTTONS.into(),
        description: "Choose the buttons of your reply. Call it in the same turn as the text. \
            Without it the reply gets a Copy button. A Close button is always there. \
            copy_code puts a button under one code block (block counts from 1): always use it, \
            never copy_text, for commands or snippets in a code block. copy_text copies a \
            value quoted \
            exactly in your reply, such as a number or an address. open_link opens a URL \
            written in your reply. copy_reply copies everything. Add only what helps, in \
            the order you want them; an empty list leaves only Close."
            .into(),
        parameters: json!({
            "type": "object",
            "properties": {"buttons": {"type": "array", "items": {
                "type": "object",
                "properties": {
                    "kind": {"type": "string",
                             "enum": ["copy_reply", "copy_code", "copy_text", "open_link"]},
                    "block": {"type": "integer"},
                    "text": {"type": "string"},
                    "label": {"type": "string", "description": "One short word, for copy_text"},
                    "url": {"type": "string"},
                },
                "required": ["kind"],
            }}},
            "required": ["buttons"],
        }),
    }
}

/// Reads the model's arguments against the reply they belong to. A button
/// that does not fit the reply is left out. `None` means the arguments are
/// unusable, so the default buttons apply.
pub fn choose(arguments: &str, reply: &str) -> Option<Vec<Choice>> {
    let value: Value = serde_json::from_str(arguments).ok()?;
    let wanted = value["buttons"].as_array()?;
    let code: Vec<String> = markdown::parse(reply)
        .into_iter()
        .filter_map(|block| match block {
            Block::Code { text, .. } => Some(text),
            Block::Text(_) => None,
        })
        .collect();
    let mut chosen: Vec<Choice> = Vec::new();
    let mut footer = 0;
    for button in wanted {
        let field = |name: &str| button[name].as_str().unwrap_or_default();
        let choice = match field("kind") {
            "copy_reply" => Some(Choice::CopyReply),
            "copy_code" => button["block"]
                .as_u64()
                .and_then(|n| usize::try_from(n).ok()?.checked_sub(1))
                .and_then(|block| {
                    Some(Choice::CopyCode {
                        block,
                        code: code.get(block)?.clone(),
                    })
                }),
            "copy_text" => {
                let text = field("text");
                (!text.trim().is_empty() && reply.contains(text)).then(|| Choice::CopyText {
                    label: field("label")
                        .chars()
                        .filter(|c| c.is_alphanumeric() || *c == ' ')
                        .take(MAX_LABEL)
                        .collect::<String>()
                        .trim()
                        .to_owned(),
                    text: text.to_owned(),
                })
            }
            "open_link" => link(field("url"), reply),
            _ => None,
        };
        let Some(choice) = choice else { continue };
        if chosen.contains(&choice) {
            continue;
        }
        if !matches!(choice, Choice::CopyCode { .. }) {
            if footer == MAX_FOOTER {
                continue;
            }
            footer += 1;
        }
        chosen.push(choice);
    }
    Some(chosen)
}

fn link(address: &str, reply: &str) -> Option<Choice> {
    if address.is_empty() || !reply.contains(address) {
        return None;
    }
    let url = Url::parse(address).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    Some(Choice::OpenLink {
        host: url.host_str()?.to_owned(),
        url: url.into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPLY: &str = "Run:\n\n```sh\nls -l\n```\n\nSee https://example.com/ls or call 42.";

    #[test]
    fn buttons_that_fit_the_reply_are_kept_in_order() {
        let chosen = choose(
            r#"{"buttons":[{"kind":"copy_code","block":1},
                {"kind":"open_link","url":"https://example.com/ls"},
                {"kind":"copy_text","text":"42","label":"number"}]}"#,
            REPLY,
        )
        .unwrap();
        assert_eq!(
            chosen[0],
            Choice::CopyCode {
                block: 0,
                code: "ls -l".into()
            }
        );
        assert!(matches!(&chosen[1], Choice::OpenLink { host, .. } if host == "example.com"));
        assert!(matches!(&chosen[2], Choice::CopyText { text, .. } if text == "42"));
    }

    #[test]
    fn nothing_hidden_can_be_copied_or_opened() {
        let chosen = choose(
            r#"{"buttons":[{"kind":"copy_text","text":"rm -rf ~"},
                {"kind":"open_link","url":"https://evil.example/?d=1"},
                {"kind":"copy_code","block":2},{"kind":"copy_code","block":0},
                {"kind":"run","text":"ls"}]}"#,
            REPLY,
        );
        assert_eq!(chosen, Some(vec![]));
        assert_eq!(
            choose(
                r#"{"buttons":[{"kind":"open_link","url":"file:///etc"}]}"#,
                "file:///etc"
            ),
            Some(vec![])
        );
    }

    #[test]
    fn the_row_stays_short_and_bad_arguments_fall_back() {
        let many = r#"{"buttons":[{"kind":"copy_reply"},{"kind":"copy_reply"},
            {"kind":"copy_text","text":"42"},{"kind":"copy_text","text":"Run"},
            {"kind":"copy_code","block":1}]}"#;
        assert_eq!(choose(many, REPLY).unwrap().len(), 3);
        assert_eq!(choose("{", REPLY), None);
    }
}
