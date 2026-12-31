use crate::list::{Sort, SortKey, extension, visible};
use crate::volume::{Content, Entry, Health};

fn entry(name: &str, path: &str, size: u64, modified: u64, health: Health) -> Entry {
    Entry {
        name: name.into(),
        path: path.into(),
        modified,
        health,
        content: Content::Unavailable { size },
    }
}

fn sample() -> Vec<Entry> {
    vec![
        entry("b.txt", "\\z", 20, 0, Health::Partial),
        entry("A.txt", "\\y", 30, 200, Health::Overwritten),
        entry("c.log", "\\x", 10, 100, Health::Good),
    ]
}

fn sorted(key: SortKey, descending: bool) -> Vec<usize> {
    visible(&sample(), "", false, Some(Sort { key, descending }))
}

#[test]
fn keeps_scan_order_without_sort() {
    assert_eq!(visible(&sample(), "", false, None), [0, 1, 2]);
}

#[test]
fn sorts_each_column_in_both_directions() {
    for (key, ascending) in [
        (SortKey::Name, [1, 0, 2]),
        (SortKey::Path, [2, 1, 0]),
        (SortKey::Size, [2, 0, 1]),
        (SortKey::Health, [2, 0, 1]),
    ] {
        let mut reversed = ascending;
        reversed.reverse();
        assert_eq!(sorted(key, false), ascending, "{key:?}");
        assert_eq!(sorted(key, true), reversed, "{key:?}");
    }
}

#[test]
fn keeps_unknown_dates_last_in_both_directions() {
    assert_eq!(sorted(SortKey::Modified, false), [2, 1, 0]);
    assert_eq!(sorted(SortKey::Modified, true), [1, 2, 0]);
}

#[test]
fn sorts_only_the_filtered_entries() {
    let sort = Sort {
        key: SortKey::Name,
        descending: true,
    };
    assert_eq!(visible(&sample(), "TXT", true, Some(sort)), [0]);
    assert_eq!(visible(&sample(), "txt", false, Some(sort)), [0, 1]);
}

#[test]
fn clicking_a_header_sorts_then_reverses() {
    let first = Sort::clicked(None, SortKey::Size);
    let second = Sort::clicked(Some(first), SortKey::Size);
    assert!(!first.descending && second.descending);
    assert!(!Sort::clicked(Some(second), SortKey::Name).descending);
}

#[test]
fn reads_the_type_from_the_extension() {
    assert_eq!(extension("Photo.JPG"), "jpg");
    assert_eq!(extension("a.tar.gz"), "gz");
    assert_eq!(extension("LISEZMOI"), "");
    assert_eq!(extension(".gitignore"), "");
    assert_eq!(extension("fin."), "");
}

#[test]
fn sorts_by_type_then_name_with_untyped_files_last() {
    let file = |name| entry(name, "\\", 0, 0, Health::Good);
    let entries = [file("b.txt"), file("sans"), file("z.doc"), file("a.TXT")];
    let by_type = |descending| {
        let sort = Sort {
            key: SortKey::Type,
            descending,
        };
        visible(&entries, "", false, Some(sort))
    };
    assert_eq!(by_type(false), [2, 3, 0, 1]);
    assert_eq!(by_type(true), [0, 3, 2, 1]);
}
