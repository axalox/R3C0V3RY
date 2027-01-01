//! Première page d'un PDF.

use crate::preview::Picture;

#[cfg_attr(windows, path = "windows/pdf.rs")]
#[cfg_attr(target_os = "linux", path = "linux/pdf.rs")]
mod os;
pub use os::first_page;

pub struct Page {
    pub picture: Picture,
    pub pages: u32,
}
