// XFMBook, modified from rbook 0.7.13 by Devin Sterling (Apache-2.0).
//! Format-agnostic [`Manifest`]-related content.

use crate::ebook::archive;
use crate::ebook::archive::errors::ArchiveResult;
use crate::ebook::resource::{Resource, ResourceKind};
use crate::input::Many;
use crate::util::Sealed;
use std::io::Write;

/// The manifest of an [`Ebook`](super::Ebook)
/// encompassing internal [`resources`](Resource) (e.g., images, files, etc.).
pub trait Manifest<'ebook>: Sealed {
    /// The total number of [entries](ManifestEntry) that makes up the manifest.
    fn len(&self) -> usize;

    /// Returns an iterator over all [entries](ManifestEntry) in the manifest.
    fn iter(&self) -> impl Iterator<Item = impl ManifestEntry<'ebook> + 'ebook> + 'ebook;

    /// The ebook’s cover image [entry](ManifestEntry), if present.
    fn cover_image(&self) -> Option<impl ManifestEntry<'ebook> + 'ebook>;

    /// Returns an iterator over all image [entries](ManifestEntry) in the manifest.
    fn images(&self) -> impl Iterator<Item = impl ManifestEntry<'ebook> + 'ebook> + 'ebook;

    /// Returns an iterator over JavaScript [entries](ManifestEntry) in the manifest.
    fn scripts(&self) -> impl Iterator<Item = impl ManifestEntry<'ebook> + 'ebook> + 'ebook;

    /// Returns an iterator over CSS stylesheet [entries](ManifestEntry) in the manifest.
    fn styles(&self) -> impl Iterator<Item = impl ManifestEntry<'ebook> + 'ebook> + 'ebook;

    /// Returns an iterator over all font [entries](ManifestEntry) in the manifest,
    /// including legacy font MIMEs (e.g., `application/font-woff`).
    fn fonts(&self) -> impl Iterator<Item = impl ManifestEntry<'ebook> + 'ebook> + 'ebook;

    /// Returns an iterator over all audio [entries](ManifestEntry) in the manifest.
    fn audio(&self) -> impl Iterator<Item = impl ManifestEntry<'ebook> + 'ebook> + 'ebook;

    /// Returns an iterator over all video [entries](ManifestEntry) in the manifest.
    fn video(&self) -> impl Iterator<Item = impl ManifestEntry<'ebook> + 'ebook> + 'ebook;

    /// Returns an iterator over all "readable content"
    /// [entries](ManifestEntry) in the manifest.
    fn readable_content(
        &self,
    ) -> impl Iterator<Item = impl ManifestEntry<'ebook> + 'ebook> + 'ebook;

    /// Returns an iterator over all [entries](ManifestEntry) in the manifest whose
    /// resource kind matches the specified [`ResourceKind`] via the [`Many`] trait.
    fn by_kind(
        &self,
        kind: impl Many<ResourceKind<'ebook>>,
    ) -> impl Iterator<Item = impl ManifestEntry<'ebook> + 'ebook> + 'ebook;

    /// Returns `true` if there are no [entries](ManifestEntry).
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// An entry contained within a [`Manifest`], encompassing resource-related metadata.
pub trait ManifestEntry<'ebook>: Sealed {
    /// The underlying [`Resource`] a manifest entry points to.
    fn resource(&self) -> Resource<'ebook>;

    /// The [`ResourceKind`] a manifest entry represents,
    /// such as `XHTML`, `PNG`, `CSS`, etc.
    fn kind(&self) -> ResourceKind<'ebook>;

    /// returning the total number of bytes written on success.
    fn copy_bytes(&self, writer: &mut impl Write) -> ArchiveResult<u64>;

    /// Returns the associated content as a [`String`].
    fn read_str(&self) -> ArchiveResult<String> {
        archive::into_utf8_string(&self.resource(), self.read_bytes()?)
    }

    /// Returns the associated content as bytes.
    fn read_bytes(&self) -> ArchiveResult<Vec<u8>> {
        let mut vec = Vec::new();
        self.copy_bytes(&mut vec)?;
        Ok(vec)
    }
}
