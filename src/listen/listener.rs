//! Microphone capture with `AVAudioEngine` and on-device transcription with
//! `SFSpeechRecognizer`.

use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use block2::RcBlock;
use objc2::AnyThread;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::Bool;
use objc2_avf_audio::{AVAudioApplication, AVAudioEngine, AVAudioPCMBuffer, AVAudioTime};
use objc2_foundation::{
    NSArray, NSDictionary, NSError, NSLocale, NSNumber, NSString, NSTimer, NSUserDefaults,
    ns_string,
};
use objc2_speech::{
    SFSpeechAudioBufferRecognitionRequest, SFSpeechRecognitionResult, SFSpeechRecognitionTask,
    SFSpeechRecognizer, SFSpeechRecognizerAuthorizationStatus,
};

use super::audio;
use super::chime::{self, Chime};
use super::endpoint::{Endpointer, Verdict};
use super::languages;
use super::level;
use super::sound;
use crate::app;
use crate::log::log;
use crate::session::{Input, SessionEvent, SessionId};

const BUFFER_FRAMES: u32 = 2048;
/// How often endpointing is evaluated. The timer runs only while listening.
const TICK_SECONDS: f64 = 0.1;
/// Output latency and room echo after the wake chime.
const CHIME_TAIL: Duration = Duration::from_millis(120);
/// If `AVAudioEngine` delivers no buffers after starting (for example, after
/// CoreAudio reconfigures when background music pauses), restart it once.
const NO_BUFFER_RETRY: Duration = Duration::from_millis(1200);
/// If the audio worker does not start within this window (e.g. a CoreAudio HAL
/// call wedged on teardown), replace the worker thread and retry once.
const START_TIMEOUT_SECONDS: f64 = 2.5;

const MIC_DENIED: &str = "Microphone access is off. Allow winny in System Settings, \
     Privacy & Security, Microphone.";
const SPEECH_DENIED: &str = "Speech recognition is off. Allow winny in System Settings, \
     Privacy & Security, Speech Recognition.";

/// Main-thread state that exists while a session is actively capturing.
struct Active {
    timer: Retained<NSTimer>,
    endpointer: Endpointer,
    started_at: Instant,
    got_audio: Arc<AtomicBool>,
}

/// CoreAudio / Speech objects that live exclusively on the serial audio worker
/// thread so CoreAudio HAL IPC never blocks the macOS main run loop.
struct RunningAudio {
    engine: Retained<AVAudioEngine>,
    request: Retained<SFSpeechAudioBufferRecognitionRequest>,
    task: Retained<SFSpeechRecognitionTask>,
}

impl RunningAudio {
    fn stop(self) {
        // Stop the engine before removing the tap so teardown does not
        // synchronize against a live real-time render thread.
        // SAFETY: bus 0 is the bus the tap was installed on.
        unsafe {
            self.request.endAudio();
            self.task.cancel();
            self.engine.stop();
            self.engine.inputNode().removeTapOnBus(0);
            self.engine.reset();
        }
        // `self` (including `AVAudioEngine`) drops here on the audio worker thread.
    }
}

enum AudioCommand {
    Start {
        session: SessionId,
        language: Option<String>,
        open_at: Arc<OnceLock<Instant>>,
        got_audio: Arc<AtomicBool>,
    },
    Stop,
}

fn spawn_audio_worker() -> Sender<AudioCommand> {
    let (sender, receiver) = mpsc::channel();
    std::thread::Builder::new()
        .name("winny-audio".into())
        .spawn(move || {
            let mut current: Option<RunningAudio> = None;
            for command in receiver {
                autoreleasepool(|_| match command {
                    AudioCommand::Start {
                        session,
                        language,
                        open_at,
                        got_audio,
                    } => {
                        if let Some(old) = current.take() {
                            old.stop();
                        }
                        match RunningAudio::start(
                            session,
                            language.as_deref(),
                            open_at.clone(),
                            got_audio.clone(),
                        ) {
                            Ok(running) => {
                                current = Some(running);
                                app::on_main(move |app| {
                                    app.listener.started(session, open_at, got_audio)
                                });
                            }
                            Err(message) => fail(session, message),
                        }
                    }
                    AudioCommand::Stop => {
                        if let Some(old) = current.take() {
                            old.stop();
                        }
                    }
                });
            }
        })
        .expect("failed to spawn winny-audio thread");
    sender
}

fn audio_worker() -> &'static Mutex<Option<Sender<AudioCommand>>> {
    static WORKER: OnceLock<Mutex<Option<Sender<AudioCommand>>>> = OnceLock::new();
    WORKER.get_or_init(|| Mutex::new(Some(spawn_audio_worker())))
}

/// Replaces a wedged audio worker with a fresh thread so a CoreAudio HAL hang
/// cannot permanently disable the microphone until app restart.
fn reset_audio_worker() {
    if let Ok(mut slot) = audio_worker().lock() {
        *slot = Some(spawn_audio_worker());
    }
}

fn send_audio(command: AudioCommand) {
    if let Ok(mut slot) = audio_worker().lock() {
        let sender = slot.get_or_insert_with(spawn_audio_worker);
        if let Err(mpsc::SendError(cmd)) = sender.send(command) {
            let fresh = spawn_audio_worker();
            let _ = fresh.send(cmd);
            *slot = Some(fresh);
        }
    }
}

#[derive(Default)]
pub struct Listener {
    /// The session that wants audio. Late callbacks for others are dropped.
    wanted: Option<SessionId>,
    active: Option<Active>,
    /// Fires if the audio worker fails to start within `START_TIMEOUT_SECONDS`.
    start_timer: Option<Retained<NSTimer>>,
    /// Bounds automatic recovery to one retry per session.
    start_retried: bool,
    audio_retried: bool,
    /// BCP 47 language tag. `None` follows the system language.
    pub language: Option<String>,
}

impl Listener {
    /// Asks for both permissions, then starts capturing.
    pub fn start(&mut self, session: SessionId) {
        self.stop();
        self.wanted = Some(session);
        let answer = RcBlock::new(move |granted: Bool| {
            if granted.as_bool() {
                request_speech(session);
            } else {
                fail(session, MIC_DENIED.into());
            }
        });
        // SAFETY: the block is `'static` and only captures `Copy` data.
        unsafe { AVAudioApplication::requestRecordPermissionWithCompletionHandler(&answer) };
    }

    fn begin(&mut self, session: SessionId) {
        if self.wanted != Some(session) {
            return;
        }
        let open_at = Arc::new(OnceLock::new());
        let got_audio = Arc::new(AtomicBool::new(false));
        let watchdog = RcBlock::new(move |_| {
            app::on_main(move |app| app.listener.start_timed_out(session));
        });
        // SAFETY: `scheduledTimerWithTimeInterval_repeats_block` runs on the main run loop.
        let timer = unsafe {
            NSTimer::scheduledTimerWithTimeInterval_repeats_block(
                START_TIMEOUT_SECONDS,
                false,
                &watchdog,
            )
        };
        if let Some(old) = self.start_timer.replace(timer) {
            old.invalidate();
        }
        send_audio(AudioCommand::Start {
            session,
            language: self.language.clone(),
            open_at,
            got_audio,
        });
    }

    fn start_timed_out(&mut self, session: SessionId) {
        self.start_timer = None;
        if self.wanted != Some(session) || self.active.is_some() {
            return;
        }
        if !self.start_retried {
            self.start_retried = true;
            log!("microphone start timed out; resetting audio worker and retrying");
            reset_audio_worker();
            self.begin(session);
        } else {
            log!("microphone start timed out after retry");
            fail(session, "The microphone did not respond. Try again.".into());
        }
    }

    fn started(
        &mut self,
        session: SessionId,
        open_at: Arc<OnceLock<Instant>>,
        got_audio: Arc<AtomicBool>,
    ) {
        if let Some(timer) = self.start_timer.take() {
            timer.invalidate();
        }
        if self.wanted != Some(session) {
            // The session ended while `AVAudioEngine` was starting on the worker.
            send_audio(AudioCommand::Stop);
            return;
        }
        if self.audio_retried {
            // Silent recovery restart: open the gate immediately without replaying the chime.
            let _ = open_at.set(Instant::now());
        } else {
            // The chime marks the moment the microphone is really open.
            sound::play(Chime::Wake);
            let _ = open_at.set(Instant::now() + chime::duration(Chime::Wake) + CHIME_TAIL);
        }

        let tick = RcBlock::new(move |_| {
            app::on_main(move |app| app.listener.tick(session));
        });
        // SAFETY: `scheduledTimerWithTimeInterval_repeats_block` runs on the main run loop.
        let timer = unsafe {
            NSTimer::scheduledTimerWithTimeInterval_repeats_block(TICK_SECONDS, true, &tick)
        };
        let now = Instant::now();
        if let Some(old) = self.active.replace(Active {
            timer,
            endpointer: Endpointer::new(now),
            started_at: now,
            got_audio,
        }) {
            old.timer.invalidate();
        }
    }

    fn heard(&mut self, session: SessionId, transcript: String) {
        if self.wanted != Some(session) {
            return;
        }
        if let Some(active) = &mut self.active {
            active.endpointer.heard(Instant::now(), &transcript);
            if !transcript.trim().is_empty() {
                app::post(Input::Session(
                    session,
                    SessionEvent::Transcript(transcript),
                ));
            }
        }
    }

    fn heard_audio(&mut self, session: SessionId, step: u8) {
        if self.wanted != Some(session) {
            return;
        }
        if let Some(active) = &mut self.active {
            active.endpointer.heard_audio(Instant::now(), step);
        }
    }

    fn tick(&mut self, session: SessionId) {
        if self.wanted != Some(session) {
            return;
        }
        let should_restart = self.active.as_ref().is_some_and(|active| {
            !self.audio_retried
                && !active.got_audio.load(Ordering::Relaxed)
                && active.started_at.elapsed() >= NO_BUFFER_RETRY
        });
        if should_restart {
            self.audio_retried = true;
            if let Some(old) = self.active.take() {
                old.timer.invalidate();
            }
            log!("no audio buffers received; restarting microphone");
            self.begin(session);
            return;
        }
        let Some(active) = &mut self.active else {
            return;
        };
        let event = match active.endpointer.tick(Instant::now()) {
            Some(Verdict::Commit) => SessionEvent::SilenceAfterSpeech,
            Some(Verdict::NoSpeech) => SessionEvent::NoSpeechTimeout,
            None => return,
        };
        app::post(Input::Session(session, event));
    }

    fn recognizer_failed(
        &mut self,
        session: SessionId,
        domain: String,
        code: isize,
        message: String,
    ) {
        // Cancelling a task also reports an error; `wanted` filters that out.
        if self.wanted != Some(session) {
            return;
        }
        if is_no_speech_error(&domain, code, &message) {
            log!("recognizer reported no speech (domain={domain}, code={code})");
            app::post(Input::Session(session, SessionEvent::NoSpeechTimeout));
            return;
        }
        log!("recognizer error (domain={domain}, code={code}): {message}");
        fail(
            session,
            format!("Speech recognition failed: {message}. Try again."),
        );
    }

    /// Stops the engine on the audio worker, which turns the microphone indicator off.
    pub fn stop(&mut self) {
        self.wanted = None;
        self.start_retried = false;
        self.audio_retried = false;
        if let Some(timer) = self.start_timer.take() {
            timer.invalidate();
        }
        if let Some(active) = self.active.take() {
            active.timer.invalidate();
        }
        send_audio(AudioCommand::Stop);
    }
}

fn request_speech(session: SessionId) {
    let answer = RcBlock::new(move |status: SFSpeechRecognizerAuthorizationStatus| {
        if status == SFSpeechRecognizerAuthorizationStatus::Authorized {
            app::on_main(move |app| app.listener.begin(session));
        } else {
            fail(session, SPEECH_DENIED.into());
        }
    });
    // SAFETY: the block is `'static` and only captures `Copy` data.
    unsafe { SFSpeechRecognizer::requestAuthorization(&answer) };
}

fn fail(session: SessionId, message: String) {
    app::post(Input::Session(session, SessionEvent::Failed(message)));
}

/// The languages this Mac can recognize without a server, as tags and names
/// in the user's language, sorted by name.
/// The user's speech languages: those of the system and of dictation, mapped
/// to ones the recognizer knows, downloaded ones first.
pub fn on_device_languages() -> Vec<Language> {
    let current = NSLocale::currentLocale();
    // SAFETY: a class property read.
    let supported: Vec<String> = unsafe { SFSpeechRecognizer::supportedLocales() }
        .iter()
        .map(|locale| locale.localeIdentifier().to_string())
        .collect();
    let mut user: Vec<String> = NSLocale::preferredLanguages()
        .iter()
        .map(|tag| tag.to_string())
        .collect();
    user.extend(strings_in(
        DICTATION_PREFS,
        "DictationIMPreferredLanguageIdentifiers",
    ));
    languages::offer(&user, &supported, &downloaded())
        .into_iter()
        .map(|offer| Language {
            name: current
                .localizedStringForLocaleIdentifier(&NSString::from_str(&offer.tag))
                .to_string(),
            tag: offer.tag,
            ready: offer.ready,
        })
        .collect()
}

/// A speech language as the settings window lists it.
pub struct Language {
    pub tag: String,
    /// Its name in the user's own language, such as "German (Germany)".
    pub name: String,
    /// Downloaded, so winny can listen in it now.
    pub ready: bool,
}

const DICTATION_PREFS: &str = "com.apple.speech.recognition.AppleSpeechRecognition.prefs";

/// The languages whose dictation model is downloaded, as System Settings ›
/// Keyboard › Dictation records them: `{"de-DE": {"Installed": 1}, ...}`.
fn downloaded() -> Vec<String> {
    let defaults = NSUserDefaults::standardUserDefaults();
    let Some(domain) = defaults.persistentDomainForName(ns_string!("com.apple.assistant.support"))
    else {
        return Vec::new();
    };
    let Some(status) = domain
        .objectForKey(ns_string!("Offline Dictation Status"))
        .and_then(|value| value.downcast::<NSDictionary>().ok())
    else {
        return Vec::new();
    };
    let installed = ns_string!("Installed");
    status
        .allKeys()
        .iter()
        .filter_map(|key| {
            let key = key.downcast::<NSString>().ok()?;
            let entry = status.objectForKey(&key)?.downcast::<NSDictionary>().ok()?;
            let flag = entry.objectForKey(installed)?.downcast::<NSNumber>().ok()?;
            flag.boolValue().then(|| key.to_string())
        })
        .collect()
}

/// The strings of an array kept under `key` in another app's preferences.
fn strings_in(domain: &str, key: &str) -> Vec<String> {
    NSUserDefaults::standardUserDefaults()
        .persistentDomainForName(&NSString::from_str(domain))
        .and_then(|domain| domain.objectForKey(&NSString::from_str(key)))
        .and_then(|value| value.downcast::<NSArray>().ok())
        .map(|list| {
            list.iter()
                .filter_map(|item| item.downcast::<NSString>().ok())
                .map(|tag| tag.to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// A recognizer that is guaranteed to work without sending audio anywhere.
fn on_device_recognizer(language: Option<&str>) -> Result<Retained<SFSpeechRecognizer>, String> {
    let tag = match language {
        Some(tag) => NSString::from_str(tag),
        None => NSLocale::preferredLanguages()
            .firstObject()
            .ok_or("No system language is set.")?,
    };
    let locale = NSLocale::localeWithLocaleIdentifier(&tag);
    // SAFETY: plain initializer and property reads.
    unsafe {
        let recognizer = SFSpeechRecognizer::initWithLocale(SFSpeechRecognizer::alloc(), &locale)
            .ok_or_else(|| {
            format!("Speech recognition does not support {tag}. Set another language.")
        })?;
        if !recognizer.supportsOnDeviceRecognition() {
            return Err(format!(
                "{tag} cannot be recognized on this Mac. Set another language, or add it \
                 under System Settings, Keyboard, Dictation."
            ));
        }
        if !recognizer.isAvailable() {
            return Err("Speech recognition is unavailable. Try again in a moment.".into());
        }
        Ok(recognizer)
    }
}

impl RunningAudio {
    fn start(
        session: SessionId,
        language: Option<&str>,
        open_at: Arc<OnceLock<Instant>>,
        got_audio: Arc<AtomicBool>,
    ) -> Result<Self, String> {
        let recognizer = on_device_recognizer(language)?;
        // SAFETY: fresh objects, configured on the dedicated serial audio thread.
        unsafe {
            let engine = AVAudioEngine::new();
            let input = engine.inputNode();
            let unit: *mut std::ffi::c_void = objc2::msg_send![&input, audioUnit];
            if !unit.is_null() {
                audio::avoid_headset_microphone(unit)?;
            }
            let format = input.outputFormatForBus(0);
            // Installing a tap with an empty format raises an Objective-C exception.
            if format.sampleRate() == 0.0 || format.channelCount() == 0 {
                return Err("No microphone found. Connect one and try again.".into());
            }

            let request = SFSpeechAudioBufferRecognitionRequest::new();
            request.setRequiresOnDeviceRecognition(true);
            request.setShouldReportPartialResults(true);

            // Audio captured while the wake chime sounds is dropped, so that
            // it never reaches the transcript. The time is set once the chime
            // plays on the main thread.
            let gate = open_at;

            // Runs on the audio thread. Appending there is the documented use.
            let sink = request.clone();
            let tap = RcBlock::new(
                move |buffer: NonNull<AVAudioPCMBuffer>, _: NonNull<AVAudioTime>| {
                    got_audio.store(true, Ordering::Relaxed);
                    if gate.get().is_none_or(|at| Instant::now() < *at) {
                        return;
                    }
                    let buffer = buffer.as_ref();
                    sink.appendAudioPCMBuffer(buffer);
                    let step = level::step(level::rms(first_channel(buffer)));
                    app::on_main(move |app| {
                        app.listener.heard_audio(session, step);
                        app.handle(Input::Session(session, SessionEvent::AudioLevel(step)));
                    });
                },
            );
            // Passing `None` uses the input node's live native format rather than
            // a cached format that can be stale right after switching off a headset.
            input.installTapOnBus_bufferSize_format_block(
                0,
                BUFFER_FRAMES,
                None,
                RcBlock::as_ptr(&tap),
            );

            let results = RcBlock::new(
                move |result: *mut SFSpeechRecognitionResult, error: *mut NSError| {
                    if let Some(result) = result.as_ref() {
                        let text = result.bestTranscription().formattedString().to_string();
                        app::on_main(move |app| app.listener.heard(session, text));
                    } else if let Some(error) = error.as_ref() {
                        let domain = error.domain().to_string();
                        let code = error.code();
                        let message = error.localizedDescription().to_string();
                        app::on_main(move |app| {
                            app.listener
                                .recognizer_failed(session, domain, code, message);
                        });
                    }
                },
            );
            let task = recognizer.recognitionTaskWithRequest_resultHandler(&request, &results);

            engine.prepare();
            if let Err(error) = engine.startAndReturnError() {
                engine.stop();
                input.removeTapOnBus(0);
                engine.reset();
                request.endAudio();
                task.cancel();
                return Err(format!(
                    "The microphone did not start: {}. Check the input device in System Settings.",
                    error.localizedDescription()
                ));
            }

            Ok(Self {
                engine,
                request,
                task,
            })
        }
    }
}

fn first_channel(buffer: &AVAudioPCMBuffer) -> &[f32] {
    // SAFETY: a float buffer holds `frameLength` samples per channel, and the
    // data lives as long as the buffer.
    unsafe {
        let channels = buffer.floatChannelData();
        if channels.is_null() {
            return &[];
        }
        std::slice::from_raw_parts((*channels).as_ptr(), buffer.frameLength() as usize)
    }
}

/// Apple's on-device recognizer reports `kAFAssistantErrorDomain` code 1110
/// ("No speech detected") when the user stays silent; treat it as a normal
/// silence timeout instead of surfacing an error card.
fn is_no_speech_error(domain: &str, code: isize, message: &str) -> bool {
    (domain == "kAFAssistantErrorDomain" && code == 1110)
        || message.trim().eq_ignore_ascii_case("no speech detected")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_speech_error_is_recognized_by_code_or_message() {
        assert!(is_no_speech_error(
            "kAFAssistantErrorDomain",
            1110,
            "Aucune parole détectée"
        ));
        assert!(is_no_speech_error("other", 0, "No speech detected"));
        assert!(!is_no_speech_error("kAFAssistantErrorDomain", 203, "Retry"));
    }
}
