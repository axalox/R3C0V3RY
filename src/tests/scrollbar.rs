use crate::scrollbar::{MIN_THUMB, scroll_for, thumb};

#[test]
fn no_thumb_when_everything_fits() {
    assert_eq!(thumb(500., 0., 0.), None);
    assert_eq!(thumb(0., 100., 0.), None);
}

#[test]
fn the_thumb_goes_from_top_to_bottom() {
    assert_eq!(thumb(500., 500., 0.), Some((0., 250.)));
    assert_eq!(thumb(500., 500., 500.), Some((250., 250.)));
}

#[test]
fn a_huge_list_keeps_a_thumb_that_can_be_grabbed() {
    let (top, height) = thumb(500., 1e7, 1e7).unwrap();
    assert_eq!(height, MIN_THUMB);
    assert_eq!(top + height, 500.);
}

#[test]
fn dragging_maps_back_to_the_scroll_position() {
    let (top, _) = thumb(400., 1200., 300.).unwrap();
    assert!((scroll_for(top, 400., 1200.) - 300.).abs() < 0.01);
    assert_eq!(scroll_for(-50., 400., 1200.), 0.);
    assert_eq!(scroll_for(9000., 400., 1200.), 1200.);
}
