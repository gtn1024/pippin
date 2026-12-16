//! Audio decoding and playback sink abstraction.

pub mod aac;

/// Consumes decoded interleaved 48 kHz stereo `i16` PCM packets from the session.
pub trait AudioSink: Send + Sync + 'static {
    fn push(&self, pcm: &[i16]);
    fn flush(&self);
}
