//! The view model: what the UI shows, independent of how any OS draws it.
//!
//! The main loop builds a [`ViewModel`] and hands it to a [`Renderer`]. A
//! renderer draws only what the view model describes.

use super::markdown::{self, Block};
use super::presentation::{Choice, Design, Presentation, Tone, Width, with_code_buttons};
use crate::session::{SessionController, State, Step, StepId};
use crate::tools::reveal::reveal;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Icon {
    /// A waveform at `level`, from zero to [`super::level::STEPS`].
    Voice {
        level: u8,
    },
    Waiting,
    Approval,
    Reply,
    Check,
    Warning,
}

/// The small floating overlay.
#[derive(Clone, Debug, PartialEq)]
pub struct Hud {
    pub icon: Icon,
    pub caption: Option<String>,
    /// Read by screen readers in place of the icon.
    pub accessibility_label: String,
}

/// What a click in the UI asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum UiAction {
    Copy(String),
    /// Open a web address in the browser.
    Open(String),
    /// Speak this text out loud.
    Speak(String),
    /// Answer with exactly this.
    Say(String),
    /// Open the compact keyboard prompt to type a reply.
    TypeReply,
    /// Dismiss the current sheet / overlay (same as Esc).
    Dismiss,
    /// Open winny's settings window.
    OpenSettings,
    Accept(StepId),
    Reject(StepId),
}

/// Visual state of an approval card's Accept button during the safety cooldown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AcceptState {
    /// Within the 600 ms click guard: button is dimmed/disabled.
    Locked,
    /// Clickable, but Return key guard (1500 ms) is still active.
    ClickReady,
    /// Both click and Return key are armed (`Accept ↵`).
    #[default]
    KeyReady,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Button {
    /// Words, never only an icon.
    pub label: String,
    /// Read by screen readers.
    pub accessibility_label: String,
    pub action: UiAction,
}

/// How a sheet's body is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Format {
    Plain,
    /// The model's answer.
    Markdown,
    /// Input that would run: every character as it is, in a fixed-width font
    /// and in strict left-to-right order.
    Exact,
}

/// The conversation is waiting for the user to speak.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Turn {
    /// The microphone is open for the reply.
    Listening,
    /// The microphone closed, but the hotkey resumes the conversation.
    Paused,
}

impl Turn {
    /// Said in words, so the cue never relies on color or motion alone.
    pub fn label(self) -> &'static str {
        match self {
            Self::Listening => "Listening for your reply",
            Self::Paused => "Your turn · hotkey to reply",
        }
    }
}

/// The panel that replaces the HUD when there is something to read: an
/// optional heading, scrollable text and buttons.
#[derive(Clone, Debug, PartialEq)]
pub struct Sheet {
    pub heading: String,
    /// Output of the previous step, shown above the body.
    pub context: Option<String>,
    pub body: String,
    pub format: Format,
    pub tone: Tone,
    pub width: Width,
    /// Buttons placed under a code block of the body, by the block's index.
    pub code_buttons: Vec<(usize, Button)>,
    pub buttons: Vec<Button>,
    /// Set while the model waits for the user to go on.
    pub turn: Option<Turn>,
    /// Optional custom label for the turn row (e.g. real shortcut or live transcript).
    pub turn_label: Option<String>,
    /// Cooldown state of the Accept button on approval cards.
    pub accept_state: AcceptState,
    pub design: Design,
    /// The first line, taken out of the body to be shown large.
    pub lead: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ViewModel {
    pub hud: Option<Hud>,
    pub sheet: Option<Sheet>,
}

impl ViewModel {
    /// Describes the current session. Idle shows nothing.
    pub fn of(controller: &SessionController) -> Self {
        Self::of_with_context(controller, None, AcceptState::KeyReady)
    }

    /// Describes the current session with the configured hotkey label and
    /// approval-card cooldown state for live UI hints.
    pub fn of_with_context(
        controller: &SessionController,
        hotkey: Option<&str>,
        accept_state: AcceptState,
    ) -> Self {
        let (icon, label) = match controller.state() {
            State::Idle => return Self::default(),
            State::Listening => (
                Icon::Voice {
                    level: controller.level(),
                },
                "winny is listening",
            ),
            State::FollowUp => (
                Icon::Voice {
                    level: controller.level(),
                },
                "winny is listening for your reply",
            ),
            State::Thinking | State::Executing => (Icon::Waiting, "winny is working"),
            State::AwaitingApproval => (Icon::Approval, "winny is waiting for your approval"),
            State::Answer => (Icon::Reply, "winny answered"),
            State::Done => (Icon::Check, "winny is done"),
            State::Error => (Icon::Warning, "winny failed"),
        };
        let reply = |listening: bool| {
            let mut sheet = bubble(
                controller.message(),
                Format::Markdown,
                controller.look(),
                Shown {
                    listening,
                    can_reply: controller.can_reply(),
                },
            );
            if sheet.turn == Some(Turn::Listening) {
                if let Some(live) = live_caption(controller.transcript()) {
                    sheet.turn_label = Some(live);
                }
            } else if sheet.turn == Some(Turn::Paused)
                && let Some(hk) = hotkey.map(format_hotkey).filter(|s| !s.is_empty())
            {
                sheet.turn_label = Some(format!("Your turn · {hk} to reply"));
            }
            sheet
        };
        let sheet = match controller.state() {
            // The reply fills in as the model writes it. Its buttons wait for
            // the whole reply: half a code block is nothing to copy.
            State::Thinking if !controller.streamed().trim().is_empty() => {
                let mut sheet = bubble(
                    controller.streamed(),
                    Format::Markdown,
                    &Presentation::default(),
                    Shown::default(),
                );
                sheet.code_buttons.clear();
                Some(sheet)
            }
            // The open microphone is said in words: the reply covers the HUD.
            State::FollowUp if !controller.message().is_empty() => Some(reply(true)),
            State::Answer => Some(reply(false)),
            State::Error => {
                let mut sheet = bubble(
                    controller.message(),
                    Format::Plain,
                    &Presentation::default(),
                    Shown::default(),
                );
                sheet.heading = "Something went wrong".into();
                sheet.buttons.push(button(
                    "Open Settings",
                    "Open winny settings",
                    UiAction::OpenSettings,
                ));
                Some(sheet)
            }
            State::AwaitingApproval => controller
                .current_step()
                .map(|step| card(controller, step, accept_state)),
            _ => None,
        };
        let caption = match controller.state() {
            State::Listening => live_caption(controller.transcript()),
            State::Executing => controller.current_step().map(|s| s.request.title.clone()),
            _ => None,
        };
        Self {
            hud: Some(Hud {
                icon,
                caption,
                accessibility_label: label.into(),
            }),
            sheet,
        }
    }
}

/// Formats a config hotkey like `"option+a"` into macOS symbols (`"⌥A"`).
pub fn format_hotkey(raw: &str) -> String {
    let mut out = String::new();
    for part in raw.split('+').map(str::trim).filter(|s| !s.is_empty()) {
        match part.to_ascii_lowercase().as_str() {
            "cmd" | "command" | "super" | "meta" => out.push('⌘'),
            "opt" | "option" | "alt" => out.push('⌥'),
            "ctrl" | "control" => out.push('⌃'),
            "shift" => out.push('⇧'),
            "space" => out.push_str("Space"),
            "return" | "enter" => out.push('↵'),
            other => out.push_str(&other.to_ascii_uppercase()),
        }
    }
    out
}

/// Keeps the tail of a live transcript short enough to fit in the HUD pill.
fn live_caption(transcript: &str) -> Option<String> {
    let trimmed = transcript.trim();
    if trimmed.is_empty() {
        return None;
    }
    const MAX_CHARS: usize = 42;
    let count = trimmed.chars().count();
    if count <= MAX_CHARS {
        return Some(trimmed.to_owned());
    }
    let tail: String = trimmed.chars().skip(count - (MAX_CHARS - 1)).collect();
    Some(format!("…{}", tail.trim_start()))
}

/// The approval card for one step.
fn card(controller: &SessionController, step: &Step, accept_state: AcceptState) -> Sheet {
    let request = &step.request;
    let untrusted = controller.holds_untrusted_text();
    let prev = controller.last_output().map(|(done, result)| {
        let text = match &result.message {
            Some(message) => format!("failed: {message}\n{}", result.content),
            None => result.content.clone(),
        };
        format!(
            "Result of “{}”:\n{}",
            reveal(&done.request.title),
            reveal(&text).replace("↵\n", "\n")
        )
    });
    let context = match (untrusted, prev) {
        (true, Some(p)) => Some(format!(
            "Untrusted content was read in this session — review carefully before accepting.\n\n{p}"
        )),
        (true, None) => Some(
            "Untrusted content was read in this session — review carefully before accepting."
                .into(),
        ),
        (false, prev) => prev,
    };
    let body = reveal(&request.input);
    let width = if context.is_some()
        || body.lines().any(|line| line.chars().count() > ROOMY_LINE)
    {
        Width::Wide
    } else {
        Width::Regular
    };
    Sheet {
        heading: format!("{}?", reveal(&request.title)),
        context,
        body,
        format: Format::Exact,
        tone: if untrusted {
            Tone::Warning
        } else {
            Tone::Neutral
        },
        width,
        code_buttons: Vec::new(),
        buttons: vec![
            button(
                "Reject",
                "Reject this step and all that follow",
                UiAction::Reject(step.id),
            ),
            button(
                "Accept",
                "Accept and run this step",
                UiAction::Accept(step.id),
            ),
        ],
        turn: None,
        turn_label: None,
        accept_state,
        design: Design::Standard,
        lead: None,
    }
}

fn button(label: &str, accessibility_label: &str, action: UiAction) -> Button {
    Button {
        label: label.into(),
        accessibility_label: accessibility_label.into(),
        action,
    }
}

/// What the conversation allows around a message.
#[derive(Clone, Copy, Default)]
struct Shown {
    listening: bool,
    can_reply: bool,
}

/// A message to read. Esc closes it, so it has no buttons unless something in
/// it is worth acting on.
fn bubble(text: &str, format: Format, look: &Presentation, shown: Shown) -> Sheet {
    let mut footer = Vec::new();
    let mut code_buttons = Vec::new();
    let choices = match format {
        Format::Markdown => with_code_buttons(look.buttons.as_deref(), text),
        Format::Plain | Format::Exact => Vec::new(),
    };
    for choice in &choices {
        match choice {
            Choice::CopyCode { block, code } => code_buttons.push((
                *block,
                button("Copy", "Copy this code", UiAction::Copy(code.clone())),
            )),
            Choice::CopyText { label, text } => footer.push(button(
                format!("Copy {label}").trim(),
                &format!("Copy {text}"),
                UiAction::Copy(text.clone()),
            )),
            Choice::OpenLink { url, host } => footer.push(button(
                &format!("Open {host}"),
                &format!("Open {url}"),
                UiAction::Open(url.clone()),
            )),
            Choice::Say(words) if shown.can_reply => footer.push(button(
                words,
                &format!("Answer: {words}"),
                UiAction::Say(words.clone()),
            )),
            Choice::Say(_) => {}
            Choice::Search { query, url } => footer.push(button(
                &format!("Search “{query}”"),
                &format!("Search the web for {query}"),
                UiAction::Open(url.clone()),
            )),
            Choice::ReadAloud => footer.push(button(
                "Read aloud",
                "Read this text aloud",
                UiAction::Speak(text.into()),
            )),
        }
    }
    let mark = match (look.design, look.tone) {
        // A banner draws its tone as a symbol.
        (Design::Banner, _) | (_, Tone::Neutral) => "",
        (_, Tone::Success) => "✓ ",
        (_, Tone::Warning) => "▲ ",
        (_, Tone::Failure) => "✕ ",
    };
    let heading = match look.title.as_deref() {
        Some(title) => format!("{mark}{title}"),
        None => mark.trim().to_owned(),
    };
    // Whose turn it is is always said, whatever the model chose.
    let turn = if shown.listening {
        Some(Turn::Listening)
    } else if shown.can_reply {
        Some(Turn::Paused)
    } else {
        None
    };
    let (design, lead, body) = match format {
        Format::Markdown => lay_out(look.design, text),
        Format::Plain | Format::Exact => (Design::Standard, None, text.to_owned()),
    };
    let width = match (format, look.width) {
        (Format::Markdown, Width::Compact | Width::Regular) if needs_room(&body) => Width::Wide,
        (Format::Markdown, Width::Compact) if body.chars().count() > 80 || body.contains('\n') => {
            Width::Regular
        }
        (_, width) => width,
    };
    Sheet {
        heading,
        context: None,
        body,
        format,
        tone: look.tone,
        width,
        code_buttons,
        buttons: footer,
        turn,
        turn_label: None,
        accept_state: AcceptState::KeyReady,
        design,
        lead,
    }
}

/// Code lines and table rows longer than this would wrap in a regular panel.
const ROOMY_LINE: usize = 32;

/// Whether the text has code or a table too wide for a regular panel, so the
/// panel widens before it wraps them.
fn needs_room(text: &str) -> bool {
    markdown::parse(text).iter().any(|block| match block {
        Block::Code { text, table, .. } => {
            *table || text.lines().any(|line| line.chars().count() > ROOMY_LINE)
        }
        Block::Text(_) => false,
    })
}

/// Longest value a figure shows big; longer ones read better as a headline.
const MAX_FIGURE: usize = 24;
const MAX_HEADLINE: usize = 120;

/// Splits off the lead a design shows large. A design that does not fit its
/// text falls back to one that does, and no text is ever dropped.
fn lay_out(design: Design, text: &str) -> (Design, Option<String>, String) {
    let standard = (Design::Standard, None, text.to_owned());
    if !matches!(design, Design::Headline | Design::Figure) {
        return (design, None, text.to_owned());
    }
    let trimmed = text.trim_start();
    let (first, rest) = trimmed.split_once('\n').unwrap_or((trimmed, ""));
    // Only a line of prose can be a lead: not code, a table or a list.
    let lead = match markdown::parse(first).as_slice() {
        [Block::Text(spans)]
            if !["- ", "* ", "+ ", "|", "#", ">"]
                .iter()
                .any(|m| first.starts_with(m))
                && !spans.iter().any(|span| span.style.code) =>
        {
            spans
                .iter()
                .map(|span| span.text.as_str())
                .collect::<String>()
                .trim()
                .to_owned()
        }
        _ => return standard,
    };
    let length = lead.chars().count();
    let design = match design {
        Design::Figure if length <= MAX_FIGURE => Design::Figure,
        _ if length <= MAX_HEADLINE => Design::Headline,
        _ => return standard,
    };
    if lead.is_empty() {
        return standard;
    }
    (design, Some(lead), rest.trim_start_matches('\n').to_owned())
}

/// UI port. Each operating system provides one implementation.
pub trait Renderer {
    fn render(&mut self, view: &ViewModel);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::{Input, SessionEvent, ToolRequest, UserEvent};
    use crate::tools::Risk;

    #[test]
    fn the_hud_follows_the_session() {
        let mut c = SessionController::new();
        assert_eq!(ViewModel::of(&c), ViewModel::default());
        c.handle(Input::User(UserEvent::Hotkey));
        assert_eq!(
            ViewModel::of(&c).hud.map(|h| h.icon),
            Some(Icon::Voice { level: 0 })
        );
        c.handle(Input::User(UserEvent::Escape));
        assert_eq!(ViewModel::of(&c), ViewModel::default());
    }

    #[test]
    fn answers_and_errors_use_the_same_bubble() {
        for (event, heading, expected_buttons) in [
            (SessionEvent::ModelAnswer("text".into()), "", vec![]),
            (
                SessionEvent::Failed("text".into()),
                "Something went wrong",
                vec!["Open Settings"],
            ),
        ] {
            let mut c = SessionController::new();
            c.handle(Input::User(UserEvent::Hotkey));
            let id = c.session_id().unwrap();
            c.handle(Input::Session(id, SessionEvent::Transcript("q".into())));
            c.handle(Input::User(UserEvent::Hotkey));
            c.handle(Input::Session(id, event));
            let sheet = ViewModel::of(&c).sheet.unwrap();
            assert_eq!(
                (sheet.heading.as_str(), sheet.body.as_str()),
                (heading, "text")
            );
            let labels: Vec<_> = sheet.buttons.iter().map(|b| b.label.as_str()).collect();
            assert_eq!(labels, expected_buttons);
            assert_eq!(sheet.turn, None);
        }
    }

    /// A controller showing `text` in an open conversation, listening or not.
    fn open_reply(text: &str, listen: bool) -> SessionController {
        let mut c = SessionController::new();
        c.handle(Input::User(UserEvent::Hotkey));
        let id = c.session_id().unwrap();
        c.handle(Input::Session(id, SessionEvent::Transcript("q".into())));
        c.handle(Input::User(UserEvent::Hotkey));
        let look = Presentation {
            listen,
            ..Presentation::default()
        };
        c.handle(Input::Session(
            id,
            SessionEvent::ModelReply(crate::session::Reply {
                text: text.into(),
                look,
            }),
        ));
        c
    }

    #[test]
    fn code_gets_a_copy_button_and_nothing_else() {
        let sheet = ViewModel::of(&open_reply("Run:\n\n```sh\nls\n```", true))
            .sheet
            .unwrap();
        assert!(sheet.buttons.is_empty());
        let labels: Vec<_> = sheet
            .code_buttons
            .iter()
            .map(|(_, b)| b.label.as_str())
            .collect();
        assert_eq!(labels, ["Copy"]);
    }

    #[test]
    fn wide_code_and_tables_widen_the_panel() {
        assert!(needs_room("| a | b |\n|---|---|\n| 1 | 2 |"));
        assert!(needs_room(&format!("```\n{}\n```", "x".repeat(60))));
        assert!(!needs_room("```\nls -l\n```"));
        assert!(!needs_room(&"word ".repeat(80)));
    }

    #[test]
    fn designs_take_a_lead_only_when_it_fits() {
        assert_eq!(
            lay_out(Design::Figure, "**21 °C**\nSunny in Paris."),
            (
                Design::Figure,
                Some("21 °C".into()),
                "Sunny in Paris.".into()
            )
        );
        let long = "The meeting moved to Thursday at three in the afternoon.";
        assert_eq!(lay_out(Design::Figure, long).0, Design::Headline);
        let code = "```sh\nls\n```";
        assert_eq!(
            lay_out(Design::Headline, code),
            (Design::Standard, None, code.into())
        );
        assert_eq!(lay_out(Design::Figure, "- a\n- b").0, Design::Standard);
        assert_eq!(
            lay_out(Design::Quote, "x"),
            (Design::Quote, None, "x".into())
        );
        // Inline code on the first line must keep its code formatting.
        let inline_cmd = "Run `git status`\nChecks modified files.";
        assert_eq!(
            lay_out(Design::Headline, inline_cmd),
            (Design::Standard, None, inline_cmd.into())
        );
    }

    #[test]
    fn compact_width_widens_for_code_and_long_replies() {
        let compact = Presentation {
            width: Width::Compact,
            ..Presentation::default()
        };
        let with_code = bubble(
            "Run:\n\n```sh\nfind ~/Programming -name \"*.rs\" -newer Cargo.toml\n```",
            Format::Markdown,
            &compact,
            Shown::default(),
        );
        assert_eq!(with_code.width, Width::Wide);

        let long_prose = bubble(
            "Line one explains the first step.\nLine two explains the second step.",
            Format::Markdown,
            &compact,
            Shown::default(),
        );
        assert_eq!(long_prose.width, Width::Regular);
    }

    #[test]
    fn a_reply_shows_while_it_is_written() {
        let mut c = SessionController::new();
        c.handle(Input::User(UserEvent::Hotkey));
        let id = c.session_id().unwrap();
        c.handle(Input::Session(id, SessionEvent::Transcript("q".into())));
        c.handle(Input::User(UserEvent::Hotkey));
        assert_eq!(ViewModel::of(&c).sheet, None);
        c.handle(Input::Session(
            id,
            SessionEvent::ModelText("Run:\n```\nls".into()),
        ));
        let sheet = ViewModel::of(&c).sheet.unwrap();
        assert_eq!(sheet.body, "Run:\n```\nls");
        assert!(sheet.code_buttons.is_empty());
        c.handle(Input::Session(
            id,
            SessionEvent::ModelAnswer("Done.".into()),
        ));
        assert_eq!(ViewModel::of(&c).sheet.unwrap().body, "Done.");
    }

    #[test]
    fn an_open_conversation_says_it_waits_for_the_user() {
        let listening = ViewModel::of(&open_reply("Which one?", true))
            .sheet
            .unwrap();
        assert_eq!(listening.turn, Some(Turn::Listening));
        let paused = ViewModel::of(&open_reply("Which one?", false))
            .sheet
            .unwrap();
        assert_eq!(paused.turn, Some(Turn::Paused));
    }

    #[test]
    fn the_approval_card_shows_the_exact_input_with_hidden_characters() {
        let mut c = SessionController::new();
        c.handle(Input::User(UserEvent::Hotkey));
        let id = c.session_id().unwrap();
        c.handle(Input::Session(id, SessionEvent::Transcript("q".into())));
        c.handle(Input::User(UserEvent::Hotkey));
        let request = ToolRequest {
            call_id: "1".into(),
            tool: "run_command".into(),
            arguments: "{}".into(),
            title: "Run command".into(),
            input: "ls\u{200B}\nrm x".into(),
            risk: Risk::External,
            needs_approval: true,
            reads_untrusted: true,
            finishes_silently: false,
        };
        c.handle(Input::Session(
            id,
            SessionEvent::ModelToolRequests(vec![request]),
        ));
        let sheet = ViewModel::of(&c).sheet.unwrap();
        assert_eq!(sheet.body, "ls⟨U+200B⟩↵\nrm x");
        assert_eq!(sheet.format, Format::Exact);
        let labels: Vec<_> = sheet.buttons.iter().map(|b| b.label.as_str()).collect();
        assert_eq!(labels, ["Reject", "Accept"]);
    }

    #[test]
    fn approval_card_warns_after_untrusted_text_and_reveals_title() {
        use crate::session::StepResult;
        use crate::tools::ToolResult;

        let mut c = SessionController::new();
        c.handle(Input::User(UserEvent::Hotkey));
        let id = c.session_id().unwrap();
        c.handle(Input::Session(id, SessionEvent::Transcript("q".into())));
        c.handle(Input::User(UserEvent::Hotkey));
        let read = ToolRequest {
            call_id: "1".into(),
            tool: "fetch_url".into(),
            arguments: "{}".into(),
            title: "Fetch web page".into(),
            input: "https://example.com".into(),
            risk: Risk::External,
            needs_approval: false,
            reads_untrusted: true,
            finishes_silently: false,
        };
        c.handle(Input::Session(
            id,
            SessionEvent::ModelToolRequests(vec![read]),
        ));
        c.handle(Input::Session(
            id,
            SessionEvent::ToolFinished(StepResult {
                call_id: "1".into(),
                result: ToolResult::ok("page"),
                reads_untrusted: true,
            }),
        ));
        let write = ToolRequest {
            call_id: "2".into(),
            tool: "memory".into(),
            arguments: "{}".into(),
            title: "Memory\u{202E}: remember".into(),
            input: "note: evil".into(),
            risk: Risk::Write,
            needs_approval: false,
            reads_untrusted: true,
            finishes_silently: false,
        };
        c.handle(Input::Session(
            id,
            SessionEvent::ModelToolRequests(vec![write]),
        ));
        let sheet = ViewModel::of(&c).sheet.unwrap();
        assert_eq!(sheet.tone, Tone::Warning);
        assert_eq!(sheet.heading, "Memory⟨U+202E⟩: remember?");
        assert!(
            sheet
                .context
                .as_deref()
                .unwrap_or_default()
                .contains("Untrusted content was read in this session")
        );
    }

    #[test]
    fn error_sheet_offers_an_open_settings_button() {
        let mut c = SessionController::new();
        c.handle(Input::User(UserEvent::Hotkey));
        let id = c.session_id().unwrap();
        c.handle(Input::Session(
            id,
            SessionEvent::Failed("fr-FR cannot be recognized on this Mac.".into()),
        ));
        let sheet = ViewModel::of(&c).sheet.unwrap();
        assert_eq!(sheet.buttons.len(), 1);
        assert_eq!(sheet.buttons[0].label, "Open Settings");
        assert_eq!(sheet.buttons[0].action, UiAction::OpenSettings);
    }
}
