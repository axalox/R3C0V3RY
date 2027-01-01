//! La vidéo d'essai est fabriquée en mémoire par GStreamer lui-même.

use std::io::Cursor;

use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;

use crate::media;

fn webm() -> Vec<u8> {
    gst::init().unwrap();
    let pipeline = gst::parse::launch(
        "videotestsrc num-buffers=60 pattern=red ! video/x-raw,width=320,height=240,framerate=10/1 \
         ! vp8enc ! webmmux streamable=true ! appsink name=out sync=false",
    )
    .unwrap()
    .downcast::<gst::Pipeline>()
    .unwrap();
    let out = pipeline
        .by_name("out")
        .unwrap()
        .downcast::<gst_app::AppSink>()
        .unwrap();
    pipeline.set_state(gst::State::Playing).unwrap();
    let mut bytes = Vec::new();
    while let Ok(sample) = out.pull_sample() {
        bytes.extend_from_slice(&sample.buffer().unwrap().map_readable().unwrap());
    }
    pipeline.set_state(gst::State::Null).unwrap();
    bytes
}

#[test]
fn takes_a_picture_from_a_video() {
    let bytes = webm();
    let size = bytes.len() as u64;
    let media = media::probe(Box::new(Cursor::new(bytes)), size, "video/webm", true).unwrap();
    let frame = media.frame.unwrap();
    assert_eq!((frame.width, frame.height), (320, 240));
}
