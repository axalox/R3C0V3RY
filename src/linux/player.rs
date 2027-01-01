//! Lecture d'un son depuis la mémoire.

use std::io::Cursor;

use gstreamer as gst;
use gstreamer::prelude::*;

use crate::media::{self, Pipeline};

/// S'arrête quand il est abandonné : changer de ligne coupe le son.
pub struct Player(Pipeline);

impl Player {
    pub fn new(bytes: &[u8], _content_type: &str) -> Result<Self, String> {
        let size = bytes.len() as u64;
        let pipeline = media::pipeline(Box::new(Cursor::new(bytes.to_vec())), size)?;
        pipeline
            .0
            .set_state(gst::State::Paused)
            .map_err(|e| e.to_string())?;
        Ok(Self(pipeline))
    }

    fn finished(&self) -> bool {
        let position = self.0.0.query_position::<gst::ClockTime>();
        let duration = self.0.0.query_duration::<gst::ClockTime>();
        matches!((position, duration), (Some(p), Some(d)) if p >= d)
    }

    pub fn toggle(&self) {
        let player = &self.0.0;
        let playing = player.current_state() == gst::State::Playing;
        // Arrivé au bout : reprendre du début.
        if self.finished() {
            let _ = player.seek_simple(gst::SeekFlags::FLUSH, gst::ClockTime::ZERO);
            let _ = player.set_state(gst::State::Playing);
        } else if playing {
            self.pause();
        } else {
            let _ = player.set_state(gst::State::Playing);
        }
    }

    pub fn pause(&self) {
        let _ = self.0.0.set_state(gst::State::Paused);
    }
}
