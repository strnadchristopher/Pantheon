use gpui::*;
use hermes_desktop_gpui::transcript::{
    CodePaint, HighlightRequest, run_fallback_highlighter, run_highlighter,
};
use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{Arc, mpsc},
    thread,
};

const CACHE_ENTRIES: usize = 48;

pub struct Highlighting {
    requests: mpsc::SyncSender<HighlightRequest>,
    pending: Vec<HighlightRequest>,
    cache: VecDeque<(HighlightRequest, Arc<CodePaint>)>,
}

impl Highlighting {
    pub fn new(worker: Option<PathBuf>, cx: &mut Context<Self>) -> Self {
        let (requests, input) = mpsc::sync_channel(8);
        let (output, results) = async_channel::bounded(8);
        thread::spawn(move || match worker {
            Some(worker) => {
                let _ = run_highlighter(worker, input, output);
            }
            None => run_fallback_highlighter(input, output),
        });
        cx.spawn(async move |entity, cx| {
            while let Ok((key, paint)) = results.recv().await {
                if entity
                    .update(cx, |model, cx| {
                        model.pending.retain(|pending| pending != &key);
                        model.cache.push_front((key, Arc::new(paint)));
                        model.cache.truncate(CACHE_ENTRIES);
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        Self {
            requests,
            pending: Vec::new(),
            cache: VecDeque::new(),
        }
    }

    pub fn paint(&self, key: &HighlightRequest) -> Option<Arc<CodePaint>> {
        self.cache
            .iter()
            .find_map(|(cached, paint)| (cached == key).then(|| paint.clone()))
    }

    pub fn request(&mut self, key: &HighlightRequest) {
        if let Some(index) = self.cache.iter().position(|(cached, _)| cached == key) {
            let hit = self.cache.remove(index).expect("located highlight");
            self.cache.push_front(hit);
        } else if !self.pending.contains(key) && self.requests.try_send(key.clone()).is_ok() {
            self.pending.push(key.clone());
        }
    }
}
