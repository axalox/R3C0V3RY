//! Ce qui sera détruit à la fermeture. Transmis au processus de destruction par
//! son entrée standard : rien n'est enregistré sur disque.

use std::path::PathBuf;

use crate::wipe::{Identity, Target};

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Plan {
    pub files: Vec<Target>,
}

impl Plan {
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    pub fn add(&mut self, target: Target) {
        self.files.retain(|t| t.path != target.path);
        self.files.push(target);
    }

    pub fn encode(&self) -> String {
        let lines = self.files.iter().map(|t| {
            let i = t.identity;
            let path = t.path.display();
            format!(
                "F\t{}\t{}\t{}\t{}\t{path}\n",
                i.serial, i.index, i.size, i.modified
            )
        });
        lines.collect()
    }

    /// `None` si la moindre ligne est invalide : on ne détruit rien à moitié compris.
    pub fn decode(text: &str) -> Option<Plan> {
        let mut plan = Plan::default();
        for line in text.lines() {
            match line.split('\t').collect::<Vec<_>>()[..] {
                ["F", serial, index, size, modified, path] => plan.files.push(Target {
                    path: PathBuf::from(path),
                    identity: Identity {
                        serial: serial.parse().ok()?,
                        index: index.parse().ok()?,
                        size: size.parse().ok()?,
                        modified: modified.parse().ok()?,
                    },
                }),
                _ => return None,
            }
        }
        Some(plan)
    }
}
