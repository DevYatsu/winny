//! Runs model requests on a background async runtime.
//!
//! The main thread stays free to draw and to react to Esc.

use std::sync::Arc;

use tokio::runtime::{Builder, Handle};
use tokio::sync::Mutex;
use tokio::task::AbortHandle;

use super::app;
use crate::adapters::config_file;
use crate::adapters::openai::{OpenAiClient, TIMEOUT};
use crate::core::agent::Conversation;
use crate::core::llm::LlmClient;
use crate::core::session::{Input, SessionEvent, SessionId};

#[derive(Clone)]
struct Live {
    client: Arc<dyn LlmClient>,
    conversation: Arc<Mutex<Conversation>>,
}

pub struct Brain {
    runtime: Handle,
    live: Option<Live>,
    task: Option<AbortHandle>,
}

impl Brain {
    pub fn new() -> std::io::Result<Self> {
        let runtime = Builder::new_current_thread().enable_all().build()?;
        let handle = runtime.handle().clone();
        // A current-thread runtime only makes progress while something blocks
        // on it. This thread sleeps in the kernel until there is work.
        std::thread::Builder::new()
            .name("winny-async".into())
            .spawn(move || runtime.block_on(std::future::pending::<()>()))?;
        Ok(Self {
            runtime: handle,
            live: None,
            task: None,
        })
    }

    /// Starts a new conversation. The config is read each time, so edits apply
    /// without a restart.
    pub fn ask(&mut self, session: SessionId, transcript: String) {
        self.cancel();
        let client = config_file::load()
            .and_then(|config| OpenAiClient::new(config, TIMEOUT).map_err(|e| e.0));
        match client {
            Ok(client) => {
                self.live = Some(Live {
                    client: Arc::new(client),
                    conversation: Arc::new(Mutex::new(Conversation::new(transcript))),
                });
                self.advance(session);
            }
            Err(message) => app::post(Input::Session(session, SessionEvent::Failed(message))),
        }
    }

    fn advance(&mut self, session: SessionId) {
        let Some(live) = self.live.clone() else {
            return;
        };
        let task = self.runtime.spawn(async move {
            let event = live
                .conversation
                .lock()
                .await
                .next(live.client.as_ref())
                .await;
            app::post(Input::Session(session, event));
        });
        self.task = Some(task.abort_handle());
    }

    /// Drops the in-flight request.
    pub fn cancel(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
        self.live = None;
    }
}
