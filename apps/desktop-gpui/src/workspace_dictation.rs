//! Dictate is one on/off switch. On: the microphone records (the button shows
//! its real input level) and, over a local gateway, the words stream in as dim
//! text after the draft. Off: the clip is transcribed and the text lands in the
//! draft, replacing the live words. Talk while dictating turns dictation off
//! first, then opens the call with those words kept in the draft.
use super::{Operation, Tile, Workspace};
use crate::{
    composer_ui::hint,
    editor::Ghost,
    probe,
    theme::Palette,
    ui::{button, row},
};
use base64::Engine;
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    dictation::{LIVE_RATE, Recorder, failure_notice, live_words_ghost, upload_data_url},
    gateway::{Mode, Reply},
    voice::Incoming,
    wire::{Transcribe, Transcription},
};
use serde_json::json;
use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

/// Live-words streams number far above Live voice's, which count up from 1 on
/// the same `audio_in` channel.
static NEXT_LIVE_STREAM: AtomicU64 = AtomicU64::new(1 << 40);

/// Dictation's live words: the preview socket (while `open`) and the words it
/// heard so far, shown until the clip's transcript replaces them.
pub(crate) struct LiveWords {
    stream: u64,
    open: bool,
    words: String,
}

/// Paint a tile's live words after its draft as it is now; with none, hide
/// live words the editor still paints (a past-prompt suggestion stays).
pub(super) fn paint_live_words(tile: &Tile, cx: &mut App) {
    let words = tile.live_words.as_ref().map(|live| live.words.clone());
    tile.draft.update(cx, |editor, cx| match &words {
        Some(words) => {
            let ghost = live_words_ghost(&editor.text, words).map(|text| Ghost {
                base: editor.text.clone(),
                text: text.into(),
                takeable: false,
            });
            editor.set_ghost(ghost, cx);
        }
        None if editor.ghost().is_some_and(|ghost| !ghost.takeable) => editor.set_ghost(None, cx),
        None => {}
    });
}

/// The microphone meter dictation and Live voice share: five bars following
/// the real input level (0-1). Its box is fixed, so it never moves its row.
pub(crate) fn level_bars(level: f32, palette: Palette) -> Div {
    let level = if level.is_finite() {
        level.clamp(0., 1.)
    } else {
        0.
    };
    row()
        .h(px(20.))
        .flex_none()
        .gap(px(2.))
        .children((0..5).map(move |index| {
            div()
                .w(px(2.))
                .h(px(3. + level * (7. + (index % 3) as f32 * 5.)))
                .rounded(px(1.))
                .bg(palette.ink)
        }))
}

impl Workspace {
    /// Open the preview socket beside the recorder. Only a local gateway speaks
    /// it; elsewhere dictation still transcribes its clip, just without live words.
    fn open_live_words(&self) -> Option<LiveWords> {
        let gateway = self.gateway.as_ref()?;
        let stream = NEXT_LIVE_STREAM.fetch_add(1, Ordering::Relaxed);
        gateway
            .live_words(json!({"audio": "open", "stream": stream, "socket": "transcribe_preview"}))
            .ok()?;
        gateway
            .live_words(json!({"audio": "send", "stream": stream,
                "message": {"sample_rate": LIVE_RATE}}))
            .ok()?;
        Some(LiveWords {
            stream,
            open: true,
            words: String::new(),
        })
    }

    /// Close a tile's preview socket; the words it showed stay until the clip's
    /// transcript replaces them.
    fn close_live_words(&mut self, key: u64) {
        let Some(live) = self
            .tile_mut(key)
            .and_then(|tile| tile.live_words.as_mut())
            .filter(|live| live.open)
        else {
            return;
        };
        live.open = false;
        let stream = live.stream;
        if let Some(gateway) = &self.gateway {
            let _ = gateway.live_words(json!({"audio": "close", "stream": stream}));
        }
    }

    /// Dictation is over (transcribed, failed or abandoned): close the socket
    /// and take the live words away.
    fn end_live_words(&mut self, key: u64, cx: &mut Context<Self>) {
        self.close_live_words(key);
        if let Some(tile) = self.tile_mut(key) {
            tile.live_words = None;
            paint_live_words(tile, cx);
        }
    }

    /// Hand the recorder's new audio to the preview socket.
    fn pump_live_words(&mut self, key: u64) {
        let Some(tile) = self.tile_mut(key) else {
            return;
        };
        let Some(stream) = tile
            .live_words
            .as_ref()
            .filter(|live| live.open)
            .map(|live| live.stream)
        else {
            return;
        };
        let Some(chunk) = tile
            .recorder
            .as_mut()
            .and_then(|recorder| recorder.live_chunk())
        else {
            return;
        };
        let sent = self.gateway.as_ref().is_some_and(|gateway| {
            gateway
                .live_words(json!({"audio": "pcm", "stream": stream,
                    "data": base64::engine::general_purpose::STANDARD.encode(chunk)}))
                .is_ok()
        });
        if !sent {
            self.close_live_words(key);
        }
    }

    /// A frame for one of dictation's live-words streams is consumed here;
    /// every other frame is handed back for Live voice.
    pub(super) fn live_words_frame(
        &mut self,
        frame: Incoming,
        cx: &mut Context<Self>,
    ) -> Option<Incoming> {
        let stream = match &frame {
            Incoming::Message { stream, .. }
            | Incoming::Pcm { stream, .. }
            | Incoming::Closed { stream, .. } => *stream,
        };
        if stream < 1 << 40 {
            return Some(frame);
        }
        // A stream this client already closed stays quiet.
        let tile = self.tabs.iter_mut().find(|tile| {
            tile.live_words
                .as_ref()
                .is_some_and(|live| live.open && live.stream == stream)
        })?;
        let live = tile.live_words.as_mut()?;
        match frame {
            Incoming::Message { message, .. } if message["type"] == "partial" => {
                live.words = message["text"].as_str().unwrap_or_default().to_owned();
                // Live words own the ghost while the microphone is on.
                paint_live_words(tile, cx);
                cx.notify();
            }
            // No live STT for this provider, or the socket ended: the clip still transcribes.
            Incoming::Message { message, .. } if message["type"] == "error" => live.open = false,
            Incoming::Closed { .. } => live.open = false,
            _ => {}
        }
        None
    }

    pub(crate) fn toggle_dictation(&mut self, key: u64, cx: &mut Context<Self>) {
        if self.voice.has_call(key) {
            return;
        }
        let starting = self
            .tile_ref(key)
            .is_some_and(|tile| tile.recorder.is_none() && !tile.transcribing);
        let live = starting.then(|| self.open_live_words()).flatten();
        if !starting {
            self.close_live_words(key);
        }
        let fixture = matches!(self.launch.mode, Mode::Fixture { .. })
            && self
                .state_dir
                .as_ref()
                .and_then(|state| state.parent())
                .is_some_and(|private| private.join("composer-mic.fixture").exists());
        let connection = self.connection;
        let Some(tile) = self.tile_mut(key) else {
            return;
        };
        if let Some(recorder) = &tile.recorder {
            recorder.stop();
            tile.transcribing = true;
            cx.notify();
            return;
        }
        if tile.transcribing {
            return;
        }
        let recorder = if fixture {
            Recorder::fixture()
        } else {
            Recorder::start()
        };
        let result = recorder.result.clone();
        tile.recorder = Some(recorder);
        tile.live_words = live;
        tile.talk_after_dictation = false;
        tile.notice = None;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(50))
                    .await;
                let result = result.try_recv();
                let done = this
                    .update(cx, |app, cx| {
                        if app.connection != connection
                            || !app
                                .tabs
                                .iter()
                                .any(|tile| tile.key == key && tile.recorder.is_some())
                        {
                            return true;
                        }
                        match result {
                            Ok(result) => {
                                // The take is whole: the clip's transcript replaces the live words.
                                app.close_live_words(key);
                                if let Some(tile) = app.tile_mut(key) {
                                    tile.recorder = None;
                                    tile.transcribing = true;
                                }
                                match result {
                                    Ok(audio) => {
                                        if !app.call(
                                            Operation::Transcribe(key),
                                            Transcribe {
                                                data_url: upload_data_url(&audio),
                                                mime_type: "audio/wav",
                                            },
                                            cx,
                                        ) {
                                            app.dictation_over(key, None, cx);
                                        }
                                    }
                                    Err(reason) => app.dictation_over(key, Some(reason), cx),
                                }
                                cx.notify();
                                true
                            }
                            Err(async_channel::TryRecvError::Closed) => {
                                if let Some(tile) = app.tile_mut(key) {
                                    tile.recorder = None;
                                }
                                app.dictation_over(
                                    key,
                                    Some("Microphone stopped unexpectedly. Try again.".into()),
                                    cx,
                                );
                                cx.notify();
                                true
                            }
                            Err(async_channel::TryRecvError::Empty) => {
                                app.pump_live_words(key);
                                cx.notify();
                                false
                            }
                        }
                    })
                    .unwrap_or(true);
                if done {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    pub(super) fn transcribed(&mut self, key: u64, reply: Reply, cx: &mut Context<Self>) {
        let Some(tile) = self.tile_mut(key) else {
            return;
        };
        let notice = match reply.decode::<Transcribe>() {
            Ok(Transcription {
                ok: true,
                transcript,
            }) if !transcript.is_empty() => {
                tile.draft
                    .update(cx, |editor, cx| editor.insert(&transcript, cx));
                None
            }
            Ok(Transcription { ok: true, .. }) => Some("No speech detected · try again".into()),
            Ok(_) => Some("Could not transcribe · try again".into()),
            // A refused recording says why (the provider's own reason); transport failures stay codes.
            Err(reason) => Some(failure_notice(&reason)),
        };
        self.dictation_over(key, notice, cx);
        cx.notify();
    }

    /// Dictation ended (its words landed, or it failed): the live words go, the
    /// notice says how it went, and a Talk pressed meanwhile opens the call now.
    fn dictation_over(&mut self, key: u64, notice: Option<String>, cx: &mut Context<Self>) {
        self.end_live_words(key, cx);
        let Some(tile) = self.tile_mut(key) else {
            return;
        };
        tile.transcribing = false;
        tile.notice = notice;
        if std::mem::take(&mut tile.talk_after_dictation) {
            self.toggle_voice(key, cx);
        }
    }

    /// Talk while dictating: turn dictation off (its words land in the draft),
    /// then the call opens.
    pub(super) fn talk_over_dictation(&mut self, key: u64, cx: &mut Context<Self>) {
        let Some(tile) = self.tile_mut(key) else {
            return;
        };
        if tile.recorder.is_none() && !tile.transcribing {
            return;
        }
        tile.talk_after_dictation = true;
        if !tile.transcribing {
            self.toggle_dictation(key, cx);
        }
        cx.notify();
    }

    pub(crate) fn dictation_button(
        &self,
        tile: &Tile,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let key = tile.key;
        let in_voice = self.voice.has_call(key);
        let recording = tile.recorder.is_some() && !tile.transcribing;
        let working = tile.transcribing;
        let level = tile.recorder.as_ref().map_or(0., Recorder::level);
        button("dictate", "", palette)
            .h(px(28.))
            .min_w(px(28.))
            .justify_center()
            .px(px(4.))
            .gap(px(6.))
            .relative()
            .children(probe::region(&self.probe, "composer-mic", None))
            .tooltip(move |_, cx| {
                hint(
                    if recording {
                        "Stop recording and transcribe"
                    } else if working {
                        "Transcribing…"
                    } else {
                        "Dictate a message"
                    },
                    palette,
                    cx,
                )
            })
            .when(recording, |button| {
                button
                    .child(level_bars(level, palette))
                    .child(div().size(px(8.)).rounded(px(2.)).bg(palette.ink))
            })
            .when(!recording && !working, |button| {
                button.child(crate::theme::icon(
                    "mic",
                    "",
                    palette.muted,
                    18.,
                    self.portal_icons,
                ))
            })
            .when(working, |button| {
                button.child(crate::ui::muted("Transcribing…", palette))
            })
            .when(in_voice, |button| button.opacity(0.45))
            .when(!working && !in_voice, |button| {
                button.on_click(cx.listener(move |app, _, _, cx| app.toggle_dictation(key, cx)))
            })
    }
}
