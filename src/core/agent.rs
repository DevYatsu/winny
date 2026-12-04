//! One conversation with the model, turned into session events.

use super::llm::{LlmClient, Message, Request};
use super::session::SessionEvent;

const SYSTEM_PROMPT: &str = "You are winny, a voice assistant on the user's Mac. \
The user's message is a speech transcript and may contain recognition errors. \
Answer in the user's language, briefly and in plain text. \
When you only had to perform an action and there is nothing to tell, reply with no text.";

/// Each session starts a new conversation: there is no memory between them.
pub struct Conversation {
    messages: Vec<Message>,
}

impl Conversation {
    pub fn new(transcript: String) -> Self {
        Self {
            messages: vec![Message::User(transcript)],
        }
    }

    /// Asks the model for its next turn.
    pub async fn next(&mut self, client: &dyn LlmClient) -> SessionEvent {
        let request = Request {
            system: SYSTEM_PROMPT,
            messages: &self.messages,
            tools: &[],
        };
        match client.complete(request).await {
            Ok(turn) => {
                let text = turn.text.as_deref().map(str::trim).unwrap_or_default();
                let event = if text.is_empty() {
                    SessionEvent::ModelDone
                } else {
                    SessionEvent::ModelAnswer(text.to_owned())
                };
                self.messages.push(Message::Assistant(turn));
                event
            }
            Err(error) => SessionEvent::Failed(error.0),
        }
    }
}
