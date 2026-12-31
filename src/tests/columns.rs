use crate::columns::{Column, MIN_WIDTH, PATH_MIN, Widths};

const ROOM: f32 = 1200.;

#[test]
fn name_follows_the_cursor() {
    let widths = Widths::default();
    let wider = widths.dragged(Column::Name, 50., ROOM);
    assert_eq!(wider.get(Column::Name), widths.get(Column::Name) + 50.);
    assert_eq!(wider.get(Column::Size), widths.get(Column::Size));
}

#[test]
fn right_columns_grow_when_their_left_edge_moves_left() {
    let widths = Widths::default();
    let wider = widths.dragged(Column::Size, -30., ROOM);
    assert_eq!(wider.get(Column::Size), widths.get(Column::Size) + 30.);
}

#[test]
fn a_column_never_vanishes() {
    let narrow = Widths::default().dragged(Column::Name, -5000., ROOM);
    assert_eq!(narrow.get(Column::Name), MIN_WIDTH);
}

#[test]
fn the_path_keeps_some_room() {
    let wide = Widths::default().dragged(Column::Name, 5000., ROOM);
    assert_eq!(wide.total() + PATH_MIN, ROOM);
}

#[test]
fn a_tiny_window_does_not_panic() {
    let widths = Widths::default().dragged(Column::Date, -500., 10.);
    assert_eq!(widths.get(Column::Date), MIN_WIDTH);
}

#[test]
fn columns_that_fit_are_left_alone() {
    let widths = Widths::default();
    assert_eq!(widths.fitted(ROOM), widths);
}

#[test]
fn a_narrower_window_shrinks_the_columns_to_fit() {
    let shown = Widths::default().fitted(500.);
    assert!((shown.total() + PATH_MIN - 500.).abs() < 0.01);
    assert!(shown.get(Column::Type) >= MIN_WIDTH);
}
