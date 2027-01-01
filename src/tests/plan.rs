use std::path::PathBuf;

use crate::plan::Plan;
use crate::wipe::{Identity, Target};

#[test]
fn survives_the_trip_to_the_destroyer() {
    let mut plan = Plan::default();
    plan.add(Target {
        path: PathBuf::from(r"C:\Données\été 2024.txt"),
        identity: Identity {
            serial: 1,
            index: 2,
            size: 3,
            modified: 4,
        },
    });
    assert_eq!(Plan::decode(&plan.encode()), Some(plan));
}

#[test]
fn rejects_anything_partly_invalid() {
    for text in ["F\tx", "D\tE", "F\t1\t2\t3\tz\tC:\\a", "n'importe quoi"] {
        assert_eq!(Plan::decode(text), None, "{text}");
    }
    assert!(Plan::decode("").unwrap().is_empty());
}

#[cfg(target_os = "linux")]
#[test]
fn carries_any_linux_file_name() {
    use std::os::unix::ffi::OsStringExt;
    let mut plan = Plan::default();
    for name in [&b"a\tb"[..], b"ligne\ncoupee", b"fin\r", b"octet \xff"] {
        plan.add(Target {
            path: std::ffi::OsString::from_vec([&b"/home/moi/"[..], name].concat()).into(),
            identity: Identity {
                serial: 1,
                index: 2,
                size: 3,
                modified: 4,
            },
        });
    }
    assert_eq!(Plan::decode(&plan.encode()), Some(plan));
}
