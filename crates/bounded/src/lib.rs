//! Bounded reading of untrusted source files.
//! Each source's reader charges one [`budget::Budget`] per file.

pub mod archive;
pub mod budget;
mod working;
pub mod xml;
