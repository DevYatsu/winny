//! Turns the Markdown of an answer into blocks a renderer can draw.
//!
//! Nothing the model wrote is dropped: link targets and raw HTML stay visible.

use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Style {
    /// Heading level from 1 to 6, or 0 for body text.
    pub heading: u8,
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub code: bool,
    /// Secondary information: markers, quotes and link targets.
    pub muted: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Span {
    pub text: String,
    pub style: Style,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    /// Flowing text. Line breaks are part of the spans.
    Text(Vec<Span>),
    /// Preformatted text, drawn on its own background.
    Code {
        language: String,
        text: String,
        /// A table, laid out as text: shown like code, but not code.
        table: bool,
    },
}

#[derive(Default)]
struct Builder {
    blocks: Vec<Block>,
    spans: Vec<Span>,
    style: Style,
    /// One entry per open list: the next number, or `None` for bullets.
    lists: Vec<Option<u64>>,
    quotes: u32,
    /// Targets of the open links, with the length of the text before each.
    links: Vec<(String, usize)>,
    /// Language and text of the open code block or table.
    code: Option<(String, String)>,
    /// The open block is a table.
    table: bool,
}

impl Builder {
    fn push(&mut self, text: &str, style: Style) {
        if let Some((_, code)) = &mut self.code {
            code.push_str(text);
            return;
        }
        let style = Style {
            muted: style.muted || self.quotes > 0,
            ..style
        };
        match self.spans.last_mut() {
            Some(last) if last.style == style => last.text.push_str(text),
            _ => self.spans.push(Span {
                text: text.to_owned(),
                style,
            }),
        }
    }

    fn text(&mut self, text: &str) {
        self.push(text, self.style);
    }

    fn length(&self) -> usize {
        self.spans.iter().map(|s| s.text.len()).sum()
    }

    /// Ensures the text ends with at least `count` line breaks, unless empty.
    fn breaks(&mut self, count: usize) {
        if self.spans.is_empty() {
            return;
        }
        let have = self
            .spans
            .iter()
            .rev()
            .flat_map(|s| s.text.chars().rev())
            .take_while(|&c| c == '\n')
            .count();
        for _ in have..count {
            self.push("\n", Style::default());
        }
    }

    /// Separates a new block from what precedes it.
    fn block(&mut self) {
        // Inside a list, the item marker already started the line.
        if self.lists.is_empty() {
            self.breaks(2);
        }
    }

    fn flush_text(&mut self) {
        if let Some(last) = self.spans.last_mut() {
            let kept = last.text.trim_end_matches('\n').len();
            last.text.truncate(kept);
        }
        self.spans.retain(|s| !s.text.is_empty());
        if !self.spans.is_empty() {
            self.blocks
                .push(Block::Text(std::mem::take(&mut self.spans)));
        }
    }

    fn open_code(&mut self, language: &str, table: bool) {
        self.flush_text();
        self.code = Some((language.to_owned(), String::new()));
        self.table = table;
    }

    fn close_code(&mut self) {
        if let Some((language, text)) = self.code.take() {
            self.blocks.push(Block::Code {
                language,
                text: text.trim_end_matches('\n').to_owned(),
                table: self.table,
            });
        }
    }

    fn start(&mut self, tag: Tag<'_>) {
        match tag {
            Tag::Paragraph => self.block(),
            Tag::Heading { level, .. } => {
                self.block();
                self.style.heading = level as u8;
            }
            Tag::BlockQuote(_) => {
                self.block();
                self.quotes += 1;
            }
            Tag::CodeBlock(kind) => {
                let language = match &kind {
                    CodeBlockKind::Fenced(info) => info.split_whitespace().next().unwrap_or(""),
                    CodeBlockKind::Indented => "",
                };
                self.open_code(language, false);
            }
            // A table keeps its columns apart in fixed-width text.
            Tag::Table(_) => self.open_code("", true),
            Tag::List(first) => {
                if self.lists.is_empty() {
                    self.breaks(2);
                }
                self.lists.push(first);
            }
            Tag::Item => {
                self.breaks(1);
                let indent = "    ".repeat(self.lists.len().saturating_sub(1));
                let marker = match self.lists.last_mut() {
                    Some(Some(number)) => {
                        *number += 1;
                        format!("{indent}{}.  ", *number - 1)
                    }
                    _ => format!("{indent}•  "),
                };
                self.push(
                    &marker,
                    Style {
                        muted: true,
                        ..Style::default()
                    },
                );
            }
            Tag::Strong => self.style.bold = true,
            Tag::Emphasis => self.style.italic = true,
            Tag::Strikethrough => self.style.strike = true,
            Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. } => {
                self.links.push((dest_url.into_string(), self.length()));
            }
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Heading(_) => self.style.heading = 0,
            TagEnd::BlockQuote(_) => self.quotes = self.quotes.saturating_sub(1),
            TagEnd::CodeBlock | TagEnd::Table => self.close_code(),
            TagEnd::TableHead | TagEnd::TableRow => {
                if let Some((_, table)) = &mut self.code {
                    let kept = table.trim_end_matches(" | ").len();
                    table.truncate(kept);
                    table.push('\n');
                }
            }
            TagEnd::TableCell => self.text(" | "),
            TagEnd::List(_) => {
                self.lists.pop();
            }
            TagEnd::Strong => self.style.bold = false,
            TagEnd::Emphasis => self.style.italic = false,
            TagEnd::Strikethrough => self.style.strike = false,
            TagEnd::Link | TagEnd::Image => {
                let Some((target, before)) = self.links.pop() else {
                    return;
                };
                let shown: String = self.spans.iter().map(|s| s.text.as_str()).collect();
                // The destination is shown unless the text already is it.
                if shown.get(before..) != Some(target.as_str()) {
                    let muted = Style {
                        muted: true,
                        ..Style::default()
                    };
                    self.push(&format!(" ({target})"), muted);
                }
            }
            _ => {}
        }
    }
}

pub fn parse(source: &str) -> Vec<Block> {
    let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH;
    let mut out = Builder::default();
    for event in Parser::new_ext(source, options) {
        match event {
            Event::Start(tag) => out.start(tag),
            Event::End(tag) => out.end(tag),
            Event::Text(text) => out.text(&text),
            Event::Code(text) => {
                let style = Style {
                    code: true,
                    ..out.style
                };
                out.push(&text, style);
            }
            Event::Html(html) | Event::InlineHtml(html) => out.text(&html),
            // A model's line breaks are usually meant to show.
            Event::SoftBreak | Event::HardBreak => out.text("\n"),
            Event::Rule => {
                out.block();
                out.text("———");
            }
            _ => {}
        }
    }
    out.close_code();
    out.flush_text();
    out.blocks
}

#[cfg(test)]
mod tests;
