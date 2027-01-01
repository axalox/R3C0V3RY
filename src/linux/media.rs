//! Son et vidéo par GStreamer, alimenté depuis la mémoire ou le disque analysé :
//! rien n'est écrit.

use std::io::{Read, Seek, SeekFrom};
use std::sync::{Arc, Mutex};

use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;
use image::{DynamicImage, RgbaImage};

use super::{MAX_SIDE, Media, Source};
use crate::preview::{self, Picture};

const UNREADABLE: &str = "Média illisible : contenu abîmé, écrasé ou module GStreamer absent.";
/// Un fichier abîmé ne doit pas bloquer l'aperçu.
const WAIT: gst::ClockTime = gst::ClockTime::from_seconds(10);
/// La première image est souvent noire : viser un peu plus loin.
const SEEK_LIMIT: gst::ClockTime = gst::ClockTime::from_seconds(3);
const BLOCK: usize = 1 << 20;

/// Un lecteur `playbin` dont les octets viennent de `source`. À l'abandon, il
/// s'arrête et libère la source.
pub struct Pipeline(pub gst::Element);

impl Drop for Pipeline {
    fn drop(&mut self) {
        // Échec sans conséquence : le lecteur est abandonné.
        let _ = self.0.set_state(gst::State::Null);
    }
}

fn feed(input: &gst_app::AppSrc, source: Arc<Mutex<Box<dyn Source>>>, size: u64) {
    input.set_stream_type(gst_app::AppStreamType::RandomAccess);
    input.set_format(gst::Format::Bytes);
    input.set_size(size.min(i64::MAX as u64) as i64);
    let reader = source.clone();
    let callbacks = gst_app::AppSrcCallbacks::builder()
        .need_data(move |input, wanted| {
            let mut block = vec![0; (wanted as usize).clamp(4096, BLOCK)];
            let read = reader.lock().ok().and_then(|mut r| r.read(&mut block).ok());
            // Fin du fichier, ou secteur illisible.
            let Some(read) = read.filter(|&n| n > 0) else {
                let _ = input.end_of_stream();
                return;
            };
            block.truncate(read);
            // Refusé seulement quand le lecteur s'arrête.
            let _ = input.push_buffer(gst::Buffer::from_mut_slice(block));
        })
        .seek_data(move |_, offset| {
            source
                .lock()
                .is_ok_and(|mut s| s.seek(SeekFrom::Start(offset)).is_ok())
        })
        .build();
    input.set_callbacks(callbacks);
}

pub fn pipeline(source: Box<dyn Source>, size: u64) -> Result<Pipeline, String> {
    gst::init().map_err(|_| UNREADABLE)?;
    let player = gst::ElementFactory::make("playbin")
        .property("uri", "appsrc://")
        .build()
        .map_err(|_| UNREADABLE)?;
    let source = Arc::new(Mutex::new(source));
    player.connect("source-setup", false, move |values| {
        let input = values.get(1)?.get::<gst::Element>().ok()?;
        let input = input.downcast::<gst_app::AppSrc>().ok()?;
        if let Ok(mut reader) = source.lock() {
            let _ = reader.seek(SeekFrom::Start(0));
        }
        feed(&input, source.clone(), size);
        None
    });
    Ok(Pipeline(player))
}

/// Attend la fin d'un changement d'état ou d'un déplacement.
fn settle(player: &gst::Element) -> Result<(), String> {
    let bus = player.bus().ok_or(UNREADABLE)?;
    let kinds = [gst::MessageType::AsyncDone, gst::MessageType::Error];
    match bus.timed_pop_filtered(WAIT, &kinds) {
        Some(message) if message.type_() == gst::MessageType::AsyncDone => Ok(()),
        _ => Err(UNREADABLE.into()),
    }
}

fn pause(player: &gst::Element) -> Result<(), String> {
    player
        .set_state(gst::State::Paused)
        .map_err(|_| UNREADABLE)?;
    settle(player)
}

fn sink(name: &str) -> Result<gst::Element, String> {
    gst::ElementFactory::make(name)
        .build()
        .map_err(|_| UNREADABLE.into())
}

/// Prépare la vidéo : images en RGBA à pixels carrés, remises d'aplomb.
fn screen(player: &gst::Element) -> gst_app::AppSink {
    let caps = gst::Caps::builder("video/x-raw")
        .field("format", "RGBA")
        .field("pixel-aspect-ratio", gst::Fraction::new(1, 1))
        .build();
    let screen = gst_app::AppSink::builder().caps(&caps).build();
    player.set_property("video-sink", &screen);
    let flip = gst::ElementFactory::make("videoflip")
        .property_from_str("video-direction", "auto")
        .build();
    if let Ok(flip) = flip {
        player.set_property("video-filter", &flip);
    }
    screen
}

fn picture(screen: &gst_app::AppSink) -> Result<Picture, String> {
    let sample = screen.try_pull_preroll(WAIT).ok_or(UNREADABLE)?;
    let caps = sample
        .caps()
        .and_then(|c| c.structure(0))
        .ok_or(UNREADABLE)?;
    let side = |name: &str| {
        let value = caps.get::<i32>(name).ok()?;
        u32::try_from(value)
            .ok()
            .filter(|&v| v > 0 && v <= MAX_SIDE)
    };
    let (Some(width), Some(height)) = (side("width"), side("height")) else {
        return Err(UNREADABLE.into());
    };
    let map = sample
        .buffer()
        .and_then(|b| b.map_readable().ok())
        .ok_or(UNREADABLE)?;
    let length = width as usize * height as usize * 4;
    let pixels = map.get(..length).ok_or(UNREADABLE)?.to_vec();
    let image = RgbaImage::from_raw(width, height, pixels).ok_or(UNREADABLE)?;
    Ok(preview::reduce(DynamicImage::ImageRgba8(image)))
}

/// Le format est reconnu à partir du contenu : `_content_type` ne sert pas.
pub fn probe(
    source: Box<dyn Source>,
    size: u64,
    _content_type: &str,
    video: bool,
) -> Result<Media, String> {
    let pipeline = pipeline(source, size)?;
    let player = &pipeline.0;
    player.set_property("audio-sink", sink("fakesink")?);
    let screen = video.then(|| screen(player));
    if screen.is_none() {
        player.set_property("video-sink", sink("fakesink")?);
    }
    pause(player)?;
    let duration = player.query_duration::<gst::ClockTime>();
    let frame = match &screen {
        Some(screen) => {
            let at = duration.map_or(gst::ClockTime::ZERO, |d| (d / 10).min(SEEK_LIMIT));
            let flags = gst::SeekFlags::FLUSH | gst::SeekFlags::KEY_UNIT;
            // Sans accès direct, la première image convient.
            if player.seek_simple(flags, at).is_ok() {
                settle(player)?;
            }
            Some(picture(screen)?)
        }
        // Refuser un fichier sans piste audio lisible.
        None if player.property::<i32>("n-audio") < 1 => return Err(UNREADABLE.into()),
        None => None,
    };
    Ok(Media {
        seconds: duration.map_or(0, |d| d.seconds()),
        frame,
    })
}
