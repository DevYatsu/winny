//! Runs model requests on a background async runtime.
//!
//! The main thread stays free to draw and to react to Esc.

use std::sync::Arc;
use std::time::{Duration, Instant};

/// How often streamed text is drawn.
const REDRAW: Duration = Duration::from_millis(50);

use tokio::runtime::{Builder, Handle};
use tokio::sync::Mutex;
use tokio::task::AbortHandle;

use super::app;
use super::computer::{MediaControl, OpenApp, OpenPath, QuitApp, SystemAction, Volume};
use super::custom_window::{
    DeleteWindow, EditWindow, ListWindows, ReadWindow, ShowWindow, WriteWindow,
};
use super::desktop::MacDesktop;
use super::keychain::Keychain;
use super::settings_window::OpenSettings;
use super::shell::RunCommand;
use super::spotify::SpotifyControl;
use crate::adapters::config_file;
use crate::adapters::{llm_client, tools};
use crate::core::agent::Conversation;
use crate::core::llm::LlmClient;
use crate::core::registry::Registry;
use crate::core::session::{Input, SessionEvent, SessionId, Step, StepResult};

#[derive(Clone)]
struct Live {
    client: Arc<dyn LlmClient>,
    conversation: Arc<Mutex<Conversation>>,
    tools: Arc<Registry>,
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
        let client = config_file::load(&Keychain)
            .and_then(|settings| llm_client(settings.config).map_err(|e| e.0));
        match client {
            Ok(client) => {
                self.live = Some(Live {
                    client,
                    conversation: Arc::new(Mutex::new(
                        Conversation::new(transcript).at(local_time()),
                    )),
                    tools: Arc::new(
                        tools::standard(Arc::new(MacDesktop))
                            .with(SpotifyControl)
                            .with(RunCommand)
                            .with(OpenSettings)
                            .with(OpenApp)
                            .with(OpenPath)
                            .with(QuitApp)
                            .with(MediaControl)
                            .with(Volume)
                            .with(SystemAction)
                            .with(ListWindows)
                            .with(ReadWindow)
                            .with(WriteWindow)
                            .with(EditWindow)
                            .with(ShowWindow)
                            .with(DeleteWindow),
                    ),
                });
                self.advance(session, Vec::new());
            }
            Err(message) => app::post(Input::Session(session, SessionEvent::Failed(message))),
        }
    }

    /// Continues the conversation with what the user said next.
    pub fn follow_up(&mut self, session: SessionId, transcript: String) {
        let Some(live) = self.live.clone() else {
            return;
        };
        self.spawn(session, async move {
            let mut conversation = live.conversation.lock().await;
            conversation.say(transcript);
            let sink = streaming(session);
            conversation
                .next_streaming(live.client.as_ref(), &live.tools, Some(&sink))
                .await
        });
    }

    /// Returns tool results to the model and waits for its next turn.
    pub fn advance(&mut self, session: SessionId, results: Vec<StepResult>) {
        let Some(live) = self.live.clone() else {
            return;
        };
        self.spawn(session, async move {
            let mut conversation = live.conversation.lock().await;
            conversation.record(&results);
            let sink = streaming(session);
            conversation
                .next_streaming(live.client.as_ref(), &live.tools, Some(&sink))
                .await
        });
    }

    pub fn execute(&mut self, session: SessionId, step: Step) {
        let Some(tools) = self.live.as_ref().map(|live| live.tools.clone()) else {
            return;
        };
        self.spawn(session, async move {
            SessionEvent::ToolFinished(StepResult {
                result: tools.execute(&step).await,
                call_id: step.request.call_id,
            })
        });
    }

    /// At most one request or tool runs at a time, so one handle is enough.
    fn spawn(
        &mut self,
        session: SessionId,
        work: impl Future<Output = SessionEvent> + Send + 'static,
    ) {
        let task = self.runtime.spawn(async move {
            app::post(Input::Session(session, work.await));
        });
        self.task = Some(task.abort_handle());
    }

    /// Drops the in-flight request or tool.
    pub fn cancel(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
        self.live = None;
    }
}

/// Sends the text written so far to the main thread, at most once per
/// `REDRAW`: drawing every piece would redraw the bubble for each word. The
/// whole reply follows when the model finishes, so a skipped piece is never
/// lost.
fn streaming(session: SessionId) -> impl Fn(&str) + Send + Sync {
    let last = std::sync::Mutex::new(None::<Instant>);
    move |text: &str| {
        let Ok(mut last) = last.lock() else {
            return;
        };
        if last.is_some_and(|at| at.elapsed() < REDRAW) {
            return;
        }
        *last = Some(Instant::now());
        app::post(Input::Session(
            session,
            SessionEvent::ModelText(text.to_owned()),
        ));
    }
}

/// The local date and time, with the time zone, in English.
fn local_time() -> String {
    // SAFETY: `time` and `localtime_r` write only into the values passed, and
    // `strftime` writes at most `buffer.len()` bytes and returns how many.
    unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut local: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&now, &mut local).is_null() {
            return String::new();
        }
        let mut buffer = [0u8; 96];
        let written = libc::strftime(
            buffer.as_mut_ptr().cast(),
            buffer.len(),
            c"%A %e %B %Y, %H:%M (%Z, UTC%z)".as_ptr(),
            &local,
        );
        String::from_utf8_lossy(&buffer[..written]).replace("  ", " ")
    }
}
