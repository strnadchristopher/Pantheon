use std::{
    cell::RefCell,
    time::{Duration, Instant},
};

thread_local!(static SAMPLES: RefCell<Vec<Duration>> = RefCell::new(Vec::with_capacity(240)));

pub struct Frame(Instant);

impl Frame {
    pub fn begin() -> Option<Self> {
        std::env::var_os("PANTHEON_FRAME_LOG").map(|_| Frame(Instant::now()))
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        let took = self.0.elapsed();
        SAMPLES.with(|s| {
            let mut s = s.borrow_mut();
            s.push(took);
            if s.len() == 240 {
                s.sort();
                eprintln!(
                    "frame_stats render p50={:?} p95={:?} max={:?}",
                    s[120], s[228], s[239]
                );
                s.clear();
            }
        });
    }
}
