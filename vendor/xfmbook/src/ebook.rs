// XFMBook, modified from rbook 0.7.13 by Devin Sterling (Apache-2.0).
//! Core format-agnostic [`Ebook`] module.

pub(super) mod archive;
pub mod element;
pub mod errors;
pub mod manifest;
pub mod metadata;
pub mod resource;
pub mod spine;
pub mod toc;

/// Deprecated module alias; please use [`rbook::epub`](crate::epub) instead.
#[deprecated(since = "0.7.4", note = "Use `rbook::epub` instead")]
pub mod epub {
    pub use crate::epub::*;
}

use crate::ebook::archive::errors::ArchiveResult;
use crate::ebook::manifest::Manifest;
use crate::ebook::metadata::Metadata;
use crate::ebook::resource::Resource;
use crate::ebook::spine::Spine;
use crate::ebook::toc::Toc;
use crate::util::Sealed;
use std::io::Write;

/// Trait that represents the core properties of an ebook.
pub trait Ebook: Sealed {
    /// Data associated with an ebook, such as
    /// [title](Metadata::title) and [author](Metadata::creators) information.
    fn metadata(&self) -> impl Metadata<'_>;

    /// The [`Manifest`], encompassing the publication [`resources`](Resource)
    /// contained within an ebook.
    fn manifest(&self) -> impl Manifest<'_>;

    /// The [`Spine`], encompassing the canonical reading-order sequence.
    fn spine(&self) -> impl Spine<'_>;

    /// The Table of Contents ([`Toc`]), encompassing navigation points.
    fn toc(&self) -> impl Toc<'_>;

    /// Returns `true` if the given [`Resource`] exists.
    fn contains_resource<'a>(&self, resource: impl Into<Resource<'a>>) -> bool {
        self.try_contains_resource(resource).unwrap_or_default()
    }

    /// Returns `Ok(true)` if the given [`Resource`] exists.
    fn try_contains_resource<'a>(&self, resource: impl Into<Resource<'a>>) -> ArchiveResult<bool>;

    /// returning the total number of bytes written on success.
    fn copy_resource<'a>(
        &self,
        resource: impl Into<Resource<'a>>,
        writer: &mut impl Write,
    ) -> ArchiveResult<u64>;

    /// Returns the content of a [`Resource`] as a string.
    fn read_resource_str<'a>(&self, resource: impl Into<Resource<'a>>) -> ArchiveResult<String> {
        let resource = resource.into();

        archive::into_utf8_string(&resource, self.read_resource_bytes(&resource)?)
    }

    /// Returns the content of a [`Resource`] as bytes.
    fn read_resource_bytes<'a>(&self, resource: impl Into<Resource<'a>>) -> ArchiveResult<Vec<u8>> {
        let mut vec = Vec::new();
        self.copy_resource(resource, &mut vec)?;
        Ok(vec)
    }
}
