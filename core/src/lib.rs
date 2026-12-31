//! Vines core: reads LabVIEW files and works out what they depend on.
//!
//! Everything here treats input as untrusted. All reads are bounds-checked, and
//! a damaged file becomes a [`model::FileRec`] with an `error`, never a panic.

#![forbid(unsafe_code)]

pub mod analyze;
pub mod archive;
pub mod demo;
pub mod json;
pub mod libfile;
pub mod links;
pub mod model;
pub mod path;
pub mod pe;
pub mod pkg;
pub mod report;
pub mod rsrc;
pub mod scan;
pub mod util;
