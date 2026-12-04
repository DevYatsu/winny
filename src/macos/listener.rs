//! Microphone capture with `AVAudioEngine`.

use std::ptr::NonNull;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::Bool;
use objc2_avf_audio::{AVAudioApplication, AVAudioEngine, AVAudioPCMBuffer, AVAudioTime};

use super::app;
use crate::core::level;
use crate::core::session::{Input, SessionEvent, SessionId};

const BUFFER_FRAMES: u32 = 2048;

const MIC_DENIED: &str = "Microphone access is off. Allow winny in System Settings, \
     Privacy & Security, Microphone.";

#[derive(Default)]
pub struct Listener {
    /// The session that wants audio. Permission answers for others are dropped.
    wanted: Option<SessionId>,
    engine: Option<Retained<AVAudioEngine>>,
}

impl Listener {
    /// Asks for microphone permission, then starts capturing.
    pub fn start(&mut self, session: SessionId) {
        self.stop();
        self.wanted = Some(session);
        let answer = RcBlock::new(move |granted: Bool| {
            let granted = granted.as_bool();
            app::on_main(move |app| {
                if granted {
                    app.listener.capture(session);
                } else {
                    fail(session, MIC_DENIED.into());
                }
            });
        });
        // SAFETY: the block is `'static` and only captures `Copy` data.
        unsafe { AVAudioApplication::requestRecordPermissionWithCompletionHandler(&answer) };
    }

    fn capture(&mut self, session: SessionId) {
        if self.wanted != Some(session) {
            return;
        }
        match start_engine(session) {
            Ok(engine) => self.engine = Some(engine),
            Err(message) => fail(session, message),
        }
    }

    /// Stops the engine, which turns the microphone indicator off.
    pub fn stop(&mut self) {
        self.wanted = None;
        if let Some(engine) = self.engine.take() {
            // SAFETY: bus 0 is the bus the tap was installed on.
            unsafe {
                engine.inputNode().removeTapOnBus(0);
                engine.stop();
            }
        }
    }
}

fn fail(session: SessionId, message: String) {
    app::post(Input::Session(session, SessionEvent::Failed(message)));
}

fn start_engine(session: SessionId) -> Result<Retained<AVAudioEngine>, String> {
    // SAFETY: a fresh engine, used only from the main thread.
    unsafe {
        let engine = AVAudioEngine::new();
        let input = engine.inputNode();
        let format = input.outputFormatForBus(0);
        // Installing a tap with an empty format raises an Objective-C exception.
        if format.sampleRate() == 0.0 || format.channelCount() == 0 {
            return Err("No microphone found. Connect one and try again.".into());
        }

        // Runs on the audio thread: it only measures and posts.
        let tap = RcBlock::new(
            move |buffer: NonNull<AVAudioPCMBuffer>, _: NonNull<AVAudioTime>| {
                let arcs = level::arcs(level::rms(first_channel(buffer.as_ref())));
                app::post(Input::Session(session, SessionEvent::AudioLevel(arcs)));
            },
        );
        input.installTapOnBus_bufferSize_format_block(
            0,
            BUFFER_FRAMES,
            Some(&format),
            RcBlock::as_ptr(&tap),
        );

        engine.prepare();
        if let Err(error) = engine.startAndReturnError() {
            input.removeTapOnBus(0);
            return Err(format!(
                "The microphone did not start: {}. Check the input device in System Settings.",
                error.localizedDescription()
            ));
        }
        Ok(engine)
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
