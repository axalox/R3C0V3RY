use crate::columns::{Column, MIN_WIDTH, Widths};
use crate::list::{Sort, SortKey};
use crate::partitions::Span;
use crate::resume::{Resume, key};
use crate::win::Source;

fn choices() -> Resume {
    Resume {
        source: "C".into(),
        deep: true,
        restorable_only: false,
        sort: Some(Sort {
            key: SortKey::Size,
            descending: true,
        }),
        widths: Widths::default().dragged(Column::Name, 40., 2000.),
        filter: "photo \"été\" \\ 2025".into(),
    }
}

#[test]
fn choices_survive_the_round_trip() {
    let code = choices().encode();
    assert!(code.bytes().all(|b| b.is_ascii_hexdigit()));
    let back = Resume::decode(&code).unwrap();
    assert_eq!(back.source, "C");
    assert!(back.deep && !back.restorable_only);
    assert!(
        back.sort
            .is_some_and(|s| s.key == SortKey::Size && s.descending)
    );
    assert_eq!(back.widths, choices().widths);
    assert_eq!(back.filter, choices().filter);
}

#[test]
fn nothing_is_restored_from_garbage() {
    for code in ["", "zz", "4", "43", "é€"] {
        assert_eq!(Resume::decode(code), None, "{code}");
    }
}

#[test]
fn absurd_widths_are_brought_back_in_range() {
    let widths = Widths::from_array([f32::NAN, -5., 1e9, 90., 80.]);
    assert_eq!(widths.get(Column::Name), MIN_WIDTH);
    assert_eq!(widths.get(Column::Type), MIN_WIDTH);
    assert!(widths.get(Column::Size) <= 4000.);
}

#[test]
fn partitions_are_told_apart() {
    let at = |offset| Source {
        letter: None,
        span: Some(Span {
            disk: 2,
            offset,
            length: 10,
        }),
        label: String::new(),
    };
    assert_ne!(key(&at(1)), key(&at(2)));
}
