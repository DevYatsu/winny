//! How the model may present a reply, and what the user can do with it.
//!
//! The model picks from a fixed vocabulary. Whatever a button copies or opens
//! must be readable in the reply, and a button that speaks for the user shows
//! exactly what it says. Nothing here can run a tool or approve one.

use serde_json::{Value, json};
use url::Url;

use super::markdown::{self, Block};
use crate::llm::ToolSpec;
use crate::tools::reveal::reveal;

pub const PRESENT: &str = "present_reply";

/// Buttons the model may add, besides those under code blocks.
const MAX_BUTTONS: usize = 4;
const MAX_LABEL: usize = 14;
/// Longest suggested answer and search, both shown whole on their button.
const MAX_SAID: usize = 24;
const MAX_TITLE: usize = 48;
const DISMISS_SECONDS: std::ops::RangeInclusive<u64> = 3..=30;
const SEARCH: &str = "https://duckduckgo.com/";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tone {
    #[default]
    Neutral,
    Success,
    Warning,
    Failure,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Width {
    Compact,
    #[default]
    Regular,
    Wide,
}

/// How the reply is laid out, from a fixed set.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Design {
    /// Text as it is.
    #[default]
    Standard,
    /// The first line as a large headline, the rest as detail.
    Headline,
    /// The first line as one big value, such as a number or a time.
    Figure,
    /// A status message, marked by its tone's color and symbol.
    Banner,
    /// Quoted or translated words, set apart from winny's own.
    Quote,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Presentation {
    pub title: Option<String>,
    pub design: Design,
    pub tone: Tone,
    pub width: Width,
    /// Open the microphone for an answer, if the conversation goes on.
    pub listen: bool,
    /// Close a finished conversation's reply after this many seconds.
    pub dismiss_after: Option<u8>,
    /// `None` when the model chose none. Code blocks get their button anyway.
    pub buttons: Option<Vec<Choice>>,
}

impl Default for Presentation {
    fn default() -> Self {
        Self {
            title: None,
            design: Design::default(),
            tone: Tone::default(),
            width: Width::default(),
            listen: true,
            dismiss_after: None,
            buttons: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Choice {
    /// Copy the code block with this index, from a button under the block.
    CopyCode { block: usize, code: String },
    /// Copy a value shown in the reply.
    CopyText { label: String, text: String },
    /// Open a link shown in the reply.
    OpenLink { url: String, host: String },
    /// A suggested answer: clicking it says exactly this.
    Say(String),
    /// Search the web for exactly this.
    Search { query: String, url: String },
    /// Speak the reply out loud.
    ReadAloud,
}

pub fn spec() -> ToolSpec {
    ToolSpec {
        name: PRESENT.into(),
        description: "Shape how your reply looks and what the user can do with it. Call it \
            in the same turn as the text, whenever it helps. All fields are optional. \
            title: a few words above the reply. design: standard for ordinary text; headline \
            when the first line is the answer and the rest is detail; figure when the first \
            line is one short value such as 21 °C, 3:45 PM or 1,024 (the rest is its caption); \
            banner for a status or confirmation; quote for a quotation, translation or \
            definition. tone: success, warning or failure marks the \
            outcome. width: compact for a word or number, wide for code or tables. listen: \
            false keeps the microphone closed when you expect no spoken answer yet. \
            dismiss_after: seconds after which a final confirmation closes by itself. \
            buttons, in the order you want them (there are none by default, and every code \
            block already gets its own Copy button; Esc closes the reply): copy_code places \
            that button explicitly (block counts from 1); copy_text \
            copies a value quoted exactly in your reply; open_link opens a URL written in \
            your reply; say offers a short suggested answer such as Yes, No or Tell me more; \
            search looks a short query up on the web; read_aloud speaks the reply; \
            Offer a button only when the user truly needs it; \
            most replies need none."
            .into(),
        parameters: json!({
            "type": "object",
            "properties": {
                "title": {"type": "string"},
                "design": {"type": "string", "enum": ["standard", "headline", "figure", "banner", "quote"]},
                "tone": {"type": "string", "enum": ["neutral", "success", "warning", "failure"]},
                "width": {"type": "string", "enum": ["compact", "regular", "wide"]},
                "listen": {"type": "boolean"},
                "dismiss_after": {"type": "integer"},
                "buttons": {"type": "array", "items": {
                    "type": "object",
                    "properties": {
                        "kind": {"type": "string", "enum": [
                            "copy_code", "copy_text", "open_link",
                            "say", "search", "read_aloud"]},
                        "block": {"type": "integer"},
                        "text": {"type": "string"},
                        "label": {"type": "string", "description": "One short word, for copy_text"},
                        "url": {"type": "string"},
                    },
                    "required": ["kind"],
                }},
            },
        }),
    }
}

/// How long a final reply stays before it hides by itself: enough to read it
/// at a relaxed pace. A reply with code stays until closed, to be copied.
pub fn reading_time(text: &str) -> Option<u8> {
    if text.contains("```") {
        return None;
    }
    let words = text.split_whitespace().count();
    let seconds = 3 + words / 3;
    u8::try_from(seconds.clamp(4, 20)).ok()
}

/// Reads the model's arguments against the reply they belong to. Whatever does
/// not fit is left out, and unusable arguments give the default presentation.
pub fn read(arguments: &str, reply: &str) -> Presentation {
    let Ok(value) = serde_json::from_str::<Value>(arguments) else {
        return Presentation::default();
    };
    Presentation {
        title: value["title"].as_str().and_then(title),
        design: match value["design"].as_str() {
            Some("headline") => Design::Headline,
            Some("figure") => Design::Figure,
            Some("banner") => Design::Banner,
            Some("quote") => Design::Quote,
            _ => Design::Standard,
        },
        tone: match value["tone"].as_str() {
            Some("success") => Tone::Success,
            Some("warning") => Tone::Warning,
            Some("failure") => Tone::Failure,
            _ => Tone::Neutral,
        },
        width: match value["width"].as_str() {
            Some("compact") => Width::Compact,
            Some("wide") => Width::Wide,
            _ => Width::Regular,
        },
        listen: value["listen"].as_bool().unwrap_or(true),
        dismiss_after: value["dismiss_after"]
            .as_u64()
            .map(|s| s.clamp(*DISMISS_SECONDS.start(), *DISMISS_SECONDS.end()))
            .and_then(|s| u8::try_from(s).ok()),
        buttons: value["buttons"].as_array().map(|b| buttons(b, reply)),
    }
}

/// One line, with nothing hidden in it.
fn title(text: &str) -> Option<String> {
    let line: String = text.trim().chars().take(MAX_TITLE).collect();
    (!line.is_empty()).then(|| reveal(&line.replace('\n', " ")))
}

/// A short single line that a button can show whole.
fn spoken(text: &str) -> Option<String> {
    let text = text.trim();
    let fits = !text.is_empty() && text.chars().count() <= MAX_SAID && reveal(text) == text;
    fits.then(|| text.to_owned())
}

/// The text of each code block of the reply, in order, and whether it is a
/// table. Tables count as blocks, as they do for the renderer.
fn code_blocks(reply: &str) -> Vec<(String, bool)> {
    markdown::parse(reply)
        .into_iter()
        .filter_map(|block| match block {
            Block::Code { text, table, .. } => Some((text, table)),
            Block::Text(_) => None,
        })
        .collect()
}

/// The model's buttons, plus a copy button under every code block that has
/// none: code is the one thing a reply always lets you copy.
pub fn with_code_buttons(chosen: Option<&[Choice]>, reply: &str) -> Vec<Choice> {
    let mut all = chosen.map(<[Choice]>::to_vec).unwrap_or_default();
    for (block, (code, table)) in code_blocks(reply).into_iter().enumerate() {
        if table {
            continue;
        }
        let covered = all
            .iter()
            .any(|c| matches!(c, Choice::CopyCode { block: b, .. } if *b == block));
        if !covered {
            all.push(Choice::CopyCode { block, code });
        }
    }
    all
}

fn buttons(wanted: &[Value], reply: &str) -> Vec<Choice> {
    let code: Vec<String> = code_blocks(reply)
        .into_iter()
        .map(|(text, _)| text)
        .collect();
    let mut chosen: Vec<Choice> = Vec::new();
    let mut counted = 0;
    for button in wanted {
        let field = |name: &str| button[name].as_str().unwrap_or_default();
        let choice = match field("kind") {
            "read_aloud" => Some(Choice::ReadAloud),
            "say" => spoken(field("text")).map(Choice::Say),
            "search" => spoken(field("text")).and_then(|query| {
                let url = Url::parse_with_params(SEARCH, [("q", &query)]).ok()?;
                Some(Choice::Search {
                    url: url.into(),
                    query,
                })
            }),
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
            if counted == MAX_BUTTONS {
                continue;
            }
            counted += 1;
        }
        chosen.push(choice);
    }
    chosen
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

    fn chosen(arguments: &str, reply: &str) -> Vec<Choice> {
        read(arguments, reply).buttons.unwrap()
    }

    #[test]
    fn buttons_that_fit_the_reply_are_kept_in_order() {
        let chosen = chosen(
            r#"{"buttons":[{"kind":"copy_code","block":1},
                {"kind":"open_link","url":"https://example.com/ls"},
                {"kind":"copy_text","text":"42","label":"number"},
                {"kind":"say","text":"Tell me more"},
                {"kind":"search","text":"ls & flags"}]}"#,
            REPLY,
        );
        assert_eq!(
            chosen[0],
            Choice::CopyCode {
                block: 0,
                code: "ls -l".into()
            }
        );
        assert!(matches!(&chosen[1], Choice::OpenLink { host, .. } if host == "example.com"));
        assert!(matches!(&chosen[2], Choice::CopyText { text, .. } if text == "42"));
        assert_eq!(chosen[3], Choice::Say("Tell me more".into()));
        assert!(
            matches!(&chosen[4], Choice::Search { url, .. } if url == "https://duckduckgo.com/?q=ls+%26+flags")
        );
    }

    #[test]
    fn nothing_hidden_can_be_copied_opened_or_said() {
        assert!(
            chosen(
                r#"{"buttons":[{"kind":"copy_text","text":"rm -rf ~"},
                    {"kind":"open_link","url":"https://evil.example/?d=1"},
                    {"kind":"copy_code","block":2},{"kind":"copy_code","block":0},
                    {"kind":"say","text":"yes\u202eon"},
                    {"kind":"say","text":"a very long answer that no button could ever show"},
                    {"kind":"run","text":"ls"}]}"#,
                REPLY,
            )
            .is_empty()
        );
        let file = r#"{"buttons":[{"kind":"open_link","url":"file:///etc"}]}"#;
        assert!(chosen(file, "file:///etc").is_empty());
    }

    #[test]
    fn every_code_block_gets_one_copy_button() {
        let reply = "```\na\n```\n\n```\nb\n```";
        let all = with_code_buttons(
            Some(&chosen(
                r#"{"buttons":[{"kind":"copy_code","block":2}]}"#,
                reply,
            )),
            reply,
        );
        assert_eq!(
            all,
            [
                Choice::CopyCode {
                    block: 1,
                    code: "b".into()
                },
                Choice::CopyCode {
                    block: 0,
                    code: "a".into()
                },
            ]
        );
        assert!(with_code_buttons(None, "no code here").is_empty());
        // The table is block 0: the code after it keeps its own index.
        let table = "| a | b |\n|---|---|\n| 1 | 2 |\n\n```\nls\n```";
        assert_eq!(
            with_code_buttons(None, table),
            [Choice::CopyCode {
                block: 1,
                code: "ls".into()
            }]
        );
    }

    #[test]
    fn final_replies_stay_as_long_as_reading_takes() {
        assert_eq!(reading_time("Paused."), Some(4));
        assert_eq!(reading_time(&"word ".repeat(30)), Some(13));
        assert_eq!(reading_time(&"word ".repeat(300)), Some(20));
        assert_eq!(reading_time("Run:\n```sh\nls\n```"), None);
    }

    #[test]
    fn the_row_stays_bounded() {
        let many: Vec<String> = (0..9)
            .map(|i| format!(r#"{{"kind":"say","text":"{i}"}}"#))
            .collect();
        let arguments = format!(r#"{{"buttons":[{}]}}"#, many.join(","));
        assert_eq!(chosen(&arguments, REPLY).len(), MAX_BUTTONS);
    }

    #[test]
    fn looks_are_read_bounded_and_fall_back() {
        let p = read(
            r#"{"title":"Done\nnow","design":"figure","tone":"success","width":"wide","listen":false,
                "dismiss_after":500}"#,
            REPLY,
        );
        assert_eq!(p.title.as_deref(), Some("Done now"));
        assert_eq!(p.design, Design::Figure);
        assert_eq!(
            (p.tone, p.width, p.listen),
            (Tone::Success, Width::Wide, false)
        );
        assert_eq!(p.dismiss_after, Some(30));
        assert_eq!(p.buttons, None);
        assert_eq!(read("{", REPLY), Presentation::default());
    }
}
