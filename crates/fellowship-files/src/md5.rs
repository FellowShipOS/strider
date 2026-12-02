//! MD5, from the shared thumbnails crate: used for thumbnail cache names
//! and fingerprinting files created by Strider so Undo never deletes a file
//! the user edited. Not used for anything that needs cryptographic security.

pub use freedesktop_thumbnails::md5::*;
