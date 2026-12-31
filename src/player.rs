//! Lecture d'un son depuis la mémoire.

use windows::Media::Core::MediaSource;
use windows::Media::Playback::{MediaPlaybackState, MediaPlayer};
use windows_core::HSTRING;

use crate::winrt;

/// S'arrête quand il est abandonné : changer de ligne coupe le son.
pub struct Player(MediaPlayer);

impl Player {
    pub fn new(bytes: &[u8], content_type: &str) -> windows_core::Result<Self> {
        winrt::initialize();
        let stream = winrt::memory_stream(bytes)?;
        let source = MediaSource::CreateFromStream(&stream, &HSTRING::from(content_type))?;
        let player = MediaPlayer::new()?;
        player.SetAutoPlay(false)?;
        player.SetSource(&source)?;
        Ok(Self(player))
    }

    fn is_playing(&self) -> bool {
        self.0
            .PlaybackSession()
            .and_then(|s| s.PlaybackState())
            .is_ok_and(|s| s == MediaPlaybackState::Playing)
    }

    pub fn toggle(&self) {
        let _ = if self.is_playing() {
            self.0.Pause()
        } else {
            self.0.Play()
        };
    }

    pub fn pause(&self) {
        let _ = self.0.Pause();
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        let _ = self.0.Pause();
        let _ = self.0.Close();
    }
}
