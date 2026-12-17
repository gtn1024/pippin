// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 pippin contributors. Protocol knowledge derived from
// iShareScreen (https://github.com/renegadelink/iShareScreen), AGPL-3.0-or-later.

//! Platform-independent protocol, media, video decoding, and session engine
//! for macOS Screen Sharing's high-performance (HEVC) mode.

pub mod audio;
pub mod errors;
pub mod fake_host;
#[cfg(test)]
mod interop_tests;
pub mod keymap;
pub mod proto;
pub mod rtp;
pub mod session;
pub mod video;

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

/// One monotonic origin per connection attempt, including retries in the same window.
#[derive(Clone, Copy)]
pub struct Startup {
    pub generation: u64,
    start: Instant,
}

impl Startup {
    pub fn begin() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self { generation: NEXT.fetch_add(1, Ordering::Relaxed), start: Instant::now() }
    }

    pub fn mark(self, stage: &'static str) {
        tracing::debug!(
            attempt = self.generation,
            elapsed_ms = self.start.elapsed().as_millis() as u64,
            stage,
            "startup"
        );
    }
}
