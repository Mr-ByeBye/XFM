// XFMBook, modified from rbook 0.7.13 by Devin Sterling (Apache-2.0).
//! Read-only EPUB index over a caller-owned resource provider.
#![forbid(unsafe_code)]
#![warn(missing_docs)]
#![cfg_attr(docsrs, feature(doc_cfg))]

////////////////////////////////////////////////////////////////////////////////
// PRIVATE API

mod parser;
mod util;

////////////////////////////////////////////////////////////////////////////////
// PUBLIC API

pub mod ebook;
/// EPUB 2 and 3 parsing and read-only views.
pub mod epub;
pub mod input;

pub use {ebook::Ebook, epub::Epub};

/// Reading and chapter-level recovery.
pub mod chapter;
mod entities;
/// Optional local file adapter. File I/O belongs on a worker thread.
#[cfg(feature = "package")]
pub mod package;

pub mod reading;
