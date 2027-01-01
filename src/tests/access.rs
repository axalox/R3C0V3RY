use std::io::{Read, Seek, SeekFrom};
use std::os::unix::net::UnixStream;

use super::{READY, answer, open_block, receive, request};

#[test]
fn passes_independent_descriptors_between_the_two_sides() {
    let path = std::env::temp_dir().join(format!("r3-acces-{}", std::process::id()));
    std::fs::write(&path, b"contenu").unwrap();
    let (mut window, helper) = UnixStream::pair().unwrap();
    let thread = std::thread::spawn(move || answer(helper, |p| std::fs::File::open(p)));
    assert_eq!(receive(&window).unwrap().0, READY);
    let name = path.to_str().unwrap();
    let mut first = request(&mut window, name).unwrap();
    let mut second = request(&mut window, name).unwrap();
    first.seek(SeekFrom::Start(3)).unwrap();
    let mut text = String::new();
    // La position de l'un ne déplace pas celle de l'autre.
    second.read_to_string(&mut text).unwrap();
    assert_eq!(text, "contenu");
    assert!(request(&mut window, "/nulle/part").is_err());
    drop(window);
    thread.join().unwrap().unwrap();
    std::fs::remove_file(path).unwrap();
}

#[test]
fn the_helper_opens_nothing_but_block_devices() {
    for path in [
        "/etc/shadow",
        "/etc/hostname",
        "/dev/null",
        "/dev/../etc/passwd",
    ] {
        assert!(open_block(path).is_err(), "{path}");
    }
}
