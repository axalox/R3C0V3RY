//! Version sans GStreamer : aucun son n'est joué.

pub struct Player;

impl Player {
    pub fn new(_bytes: &[u8], _content_type: &str) -> Result<Self, String> {
        Err("Lecture du son absente de cette version.".into())
    }

    pub fn toggle(&self) {}

    pub fn pause(&self) {}
}
