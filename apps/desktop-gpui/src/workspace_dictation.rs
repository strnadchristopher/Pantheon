use super::{Operation, Tile, Workspace};
use crate::{
    composer_ui::hint,
    probe,
    theme::Palette,
    ui::{button, row},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    dictation::{Recorder, failure_notice, upload_data_url},
    gateway::{Mode, Reply},
    wire::{Transcribe, Transcription},
};
use std::time::Duration;

impl Workspace {
    pub(crate) fn toggle_dictation(&mut self, key: u64, cx: &mut Context<Self>) {
        if self.voice.has_call(key) {
            return;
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
                                        ) && let Some(tile) = app.tile_mut(key)
                                        {
                                            tile.transcribing = false;
                                        }
                                    }
                                    Err(reason) => {
                                        if let Some(tile) = app.tile_mut(key) {
                                            tile.transcribing = false;
                                            tile.notice = Some(reason);
                                        }
                                    }
                                }
                                cx.notify();
                                true
                            }
                            Err(async_channel::TryRecvError::Closed) => {
                                if let Some(tile) = app.tile_mut(key) {
                                    tile.recorder = None;
                                    tile.transcribing = false;
                                    tile.notice =
                                        Some("Microphone stopped unexpectedly. Try again.".into());
                                }
                                cx.notify();
                                true
                            }
                            Err(async_channel::TryRecvError::Empty) => {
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
        tile.transcribing = false;
        match reply.decode::<Transcribe>() {
            Ok(Transcription {
                ok: true,
                transcript,
            }) if !transcript.is_empty() => {
                tile.draft
                    .update(cx, |editor, cx| editor.insert(&transcript, cx));
                tile.notice = None;
            }
            Ok(Transcription { ok: true, .. }) => {
                tile.notice = Some("No speech detected · try again".into())
            }
            Ok(_) => tile.notice = Some("Could not transcribe · try again".into()),
            // A refused recording says why (the provider's own reason); transport failures stay codes.
            Err(reason) => tile.notice = Some(failure_notice(&reason)),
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
                    .child(row().gap(px(2.)).children((0..5).map(move |index| {
                        div()
                            .w(px(2.))
                            .h(px(3. + level * (7. + (index % 3) as f32 * 5.)))
                            .rounded(px(1.))
                            .bg(palette.ink)
                    })))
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
