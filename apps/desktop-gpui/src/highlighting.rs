use gpui::*;
use hermes_desktop_gpui::transcript::{
    CodePaint, HighlightRequest, run_fallback_highlighter, run_highlighter,
};
use std::{
    collections::{HashMap, HashSet},
    hash::{DefaultHasher, Hash, Hasher},
    path::PathBuf,
    sync::{Arc, mpsc},
    thread,
};

const CACHE_ENTRIES: usize = 512;

fn hash_request(code: &str, language: &str, dark: bool) -> u64 {
    let mut h = DefaultHasher::new();
    dark.hash(&mut h);
    language.hash(&mut h);
    code.hash(&mut h);
    h.finish()
}

pub struct Highlighting {
    requests: mpsc::SyncSender<HighlightRequest>,
    pending: HashSet<u64>,
    cache: HashMap<u64, (HighlightRequest, Arc<CodePaint>, u64)>,
    clock: u64,
}

impl Highlighting {
    pub fn new(worker: Option<PathBuf>, cx: &mut Context<Self>) -> Self {
        let (requests, input) = mpsc::sync_channel(64);
        let (output, results) = async_channel::bounded(64);
        thread::spawn(move || match worker {
            Some(worker) => {
                let _ = run_highlighter(worker, input, output);
            }
            None => run_fallback_highlighter(input, output),
        });
        cx.spawn(async move |entity, cx| {
            while let Ok(first) = results.recv().await {
                let mut batch = vec![first];
                while let Ok(more) = results.try_recv() {
                    batch.push(more);
                    if batch.len() >= 64 {
                        break;
                    }
                }
                if entity
                    .update(cx, |model, cx| {
                        for (key, paint) in batch {
                            let h = hash_request(&key.code, key.language(), key.dark());
                            model.pending.remove(&h);
                            model.clock = model.clock.wrapping_add(1);
                            let stamp = model.clock;
                            model.cache.insert(h, (key, Arc::new(paint), stamp));
                        }
                        if model.cache.len() > CACHE_ENTRIES {
                            let drop_count = model.cache.len() - CACHE_ENTRIES * 3 / 4;
                            let mut stamps: Vec<(u64, u64)> = model
                                .cache
                                .iter()
                                .map(|(&k, &(_, _, s))| (s, k))
                                .collect();
                            stamps.sort_unstable_by_key(|&(s, _)| s);
                            for (_, k) in stamps.into_iter().take(drop_count) {
                                model.cache.remove(&k);
                            }
                        }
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
            pending: HashSet::new(),
            cache: HashMap::new(),
            clock: 0,
        }
    }

    /// Zero-allocation O(1) lookup by `(code, language, dark)`.
    pub fn paint_str(&self, code: &str, language: &str, dark: bool) -> Option<Arc<CodePaint>> {
        let h = hash_request(code, language, dark);
        self.cache.get(&h).and_then(|(cached, paint, _)| {
            (cached.dark() == dark && cached.language() == language && cached.code == code)
                .then(|| paint.clone())
        })
    }

    #[allow(dead_code)]
    pub fn paint(&self, key: &HighlightRequest) -> Option<Arc<CodePaint>> {
        self.paint_str(&key.code, key.language(), key.dark())
    }

    pub fn request(&mut self, key: &HighlightRequest) {
        let h = hash_request(&key.code, key.language(), key.dark());
        if let Some(entry) = self.cache.get_mut(&h)
            && &entry.0 == key
        {
            self.clock = self.clock.wrapping_add(1);
            entry.2 = self.clock;
            return;
        }
        if !self.pending.contains(&h) && self.requests.try_send(key.clone()).is_ok() {
            self.pending.insert(h);
        }
    }
}
