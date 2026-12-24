// XFMBook, modified from rbook 0.7.13 by Devin Sterling (Apache-2.0).
//! EPUB-specific manifest content.

use crate::ebook::archive::ResourceProvider;
use crate::ebook::archive::errors::ArchiveResult;
use crate::ebook::element::{Attributes, AttributesData, Href, Properties, PropertiesData};
use crate::ebook::manifest::{Manifest, ManifestEntry};
use crate::ebook::resource::consts::mime;
use crate::ebook::resource::{Resource, ResourceKind};
use crate::epub::consts::opf;
use crate::epub::metadata::{EpubMetadataData, EpubRefinements, EpubRefinementsData};
use crate::epub::package::EpubPackageMetaContext;
use crate::input::Many;
use crate::util::iter::IteratorExt;
use crate::util::{Sealed, doc, uri};
use indexmap::IndexMap;
use indexmap::map::Iter as HashMapIter;
use std::collections::HashSet;
use std::fmt::Debug;
use std::io::Write;
use std::iter::{Enumerate, FusedIterator};

////////////////////////////////////////////////////////////////////////////////
// PRIVATE API

/// The kinds of readable content for an epub intended for end-user reading,
/// typically `application/xhtml+xml`.
/// `text/html` is possible as well, although not as common.
const READABLE_CONTENT_MIME: [&str; 2] = [mime::XHTML, mime::HTML];
const SCRIPTS_MIME: [&str; 3] = [mime::JAVASCRIPT, mime::ECMASCRIPT, mime::JAVASCRIPT_TEXT];

#[derive(Debug, PartialEq)]
pub(super) struct EpubManifestData {
    pub(super) entries: IndexMap<String, EpubManifestEntryData>,
}

impl EpubManifestData {
    pub(super) fn new(entries: IndexMap<String, EpubManifestEntryData>) -> Self {
        Self { entries }
    }

    pub(super) fn empty() -> Self {
        Self {
            entries: IndexMap::new(),
        }
    }

    pub(super) fn by_id(&self, id: &str) -> Option<(usize, &String, &EpubManifestEntryData)> {
        self.entries.get_full(id)
    }

    pub(super) fn by_href(&self, href: &str) -> Option<(usize, &String, &EpubManifestEntryData)> {
        self.entries
            .iter()
            .enumerate()
            .find(|(_, (_, entry))| entry.href.absolute() == href || entry.href.original() == href)
            .map(|(i, (id, data))| (i, id, data))
    }

    pub(super) fn iter(&self) -> HashMapIter<'_, String, EpubManifestEntryData> {
        self.entries.iter()
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct EpubManifestEntryData {
    pub(super) href: super::PackedHref,
    pub(super) media_type: std::borrow::Cow<'static, str>,
    pub(super) extra: Option<Box<Extra>>,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Extra {
    pub(super) fallback: Option<String>,
    pub(super) media_overlay: Option<String>,
    pub(super) properties: PropertiesData,
    pub(super) attributes: AttributesData,
    pub(super) refinements: EpubRefinementsData,
}
impl std::ops::Deref for EpubManifestEntryData {
    type Target = Extra;
    fn deref(&self) -> &Extra {
        static EMPTY: std::sync::LazyLock<Extra> = std::sync::LazyLock::new(Extra::default);
        self.extra.as_deref().unwrap_or_else(|| &EMPTY)
    }
}

/// The context of an [`EpubManifestEntry`] for fallback lookup and raw resource retrieval.
#[derive(Copy, Clone)]
pub(super) struct EpubManifestContext<'ebook> {
    resource: ResourceProvider<'ebook>,
    meta_ctx: EpubPackageMetaContext<'ebook>,
    manifest: Option<&'ebook EpubManifestData>,
}

impl<'ebook> EpubManifestContext<'ebook> {
    pub(super) const fn new(
        resource: ResourceProvider<'ebook>,
        meta_ctx: EpubPackageMetaContext<'ebook>,
        manifest: Option<&'ebook EpubManifestData>,
    ) -> Self {
        Self {
            resource,
            meta_ctx,
            manifest,
        }
    }

    pub(super) fn create_entry(
        self,
        index: usize,
        id: &'ebook str,
        data: &'ebook EpubManifestEntryData,
    ) -> EpubManifestEntry<'ebook> {
        EpubManifestEntry {
            ctx: self,
            index,
            id,
            data,
        }
    }

    pub(super) fn at(&self, i: usize) -> Option<EpubManifestEntry<'ebook>> {
        let (id, entry) = self.manifest?.entries.get_index(i)?;
        Some(self.create_entry(i, id, entry))
    }
    pub(super) fn by_id(&self, id: &str) -> Option<EpubManifestEntry<'ebook>> {
        self.manifest?
            .by_id(id)
            .map(|(i, id, data)| self.create_entry(i, id, data))
    }

    pub(super) fn by_href(&self, href: &str) -> Option<EpubManifestEntry<'ebook>> {
        self.manifest?
            .by_href(href)
            .map(|(i, id, data)| self.create_entry(i, id, data))
    }
}

impl<'ebook> From<EpubManifest<'ebook>> for EpubManifestContext<'ebook> {
    fn from(manifest: EpubManifest<'ebook>) -> Self {
        manifest.ctx
    }
}

////////////////////////////////////////////////////////////////////////////////
// PUBLIC API

/// The [`Manifest`] of an [`Epub`](crate::Epub) accessible via
/// [`Epub::manifest`](super::Epub::manifest).
#[derive(Copy, Clone)]
pub struct EpubManifest<'ebook> {
    ctx: EpubManifestContext<'ebook>,
    manifest: &'ebook EpubManifestData,

    // Metadata may include references that assist manifest item lookup.
    // For example, looking up an EPUB 2 cover image.
    metadata: &'ebook EpubMetadataData,
}

impl<'ebook> EpubManifest<'ebook> {
    pub(super) fn new(
        manifest_provider: ResourceProvider<'ebook>,
        package_ctx: EpubPackageMetaContext<'ebook>,
        manifest: &'ebook EpubManifestData,
        metadata: &'ebook EpubMetadataData,
    ) -> Self {
        Self {
            ctx: EpubManifestContext::new(manifest_provider, package_ctx, Some(manifest)),
            manifest,
            metadata,
        }
    }

    /// Returns the associated [entry](EpubManifestEntry) if the given `index` is less than
    /// [`Self::len`], otherwise [`None`].
    pub fn get(&self, index: usize) -> Option<EpubManifestEntry<'ebook>> {
        self.manifest
            .entries
            .get_index(index)
            .map(|(id, data)| self.ctx.create_entry(index, id, data))
    }

    /// Returns the [entry](EpubManifestEntry) matching the given [`id`](EpubManifestEntry::id),
    /// or [`None`] if not found.
    pub fn by_id(&self, id: &str) -> Option<EpubManifestEntry<'ebook>> {
        self.manifest
            .by_id(id)
            .map(|(i, id, data)| self.ctx.create_entry(i, id, data))
    }

    /// Returns the [entry](EpubManifestEntry) matching the given `href`,
    /// or [`None`] if not found.
    pub fn by_href(&self, href: &str) -> Option<EpubManifestEntry<'ebook>> {
        self.manifest
            // Call `uri::path` to omit the query/fragment portion, if present
            .by_href(uri::path(href))
            .map(|(i, id, data)| self.ctx.create_entry(i, id, data))
    }

    /// Returns an iterator over all [entries](EpubManifestEntry) in the
    /// [manifest](EpubManifest) whose [`properties`](EpubManifestEntry::properties)
    /// contains the specified `property`.
    pub fn by_property(
        &self,
        property: &'ebook str,
    ) -> impl Iterator<Item = EpubManifestEntry<'ebook>> + 'ebook {
        let ctx = self.ctx;

        self.manifest
            .iter()
            .enumerate()
            .filter(|(_, (_, data))| data.properties.has_property(property))
            .map(move |(i, (id, data))| ctx.create_entry(i, id, data))
    }

    /// The total number of [entries](EpubManifestEntry) that makes up the manifest.
    #[doc = doc::inherent!(Manifest, len)]
    pub fn len(&self) -> usize {
        self.manifest.entries.len()
    }

    /// Returns `true` if there are no [entries](EpubManifestEntry).
    #[doc = doc::inherent!(Manifest, is_empty)]
    pub fn is_empty(&self) -> bool {
        Manifest::is_empty(self)
    }

    /// Returns an iterator over all [entries](EpubManifestEntry) in the manifest.
    #[doc = doc::inherent!(Manifest, iter)]
    ///
    pub fn iter(&self) -> EpubManifestIter<'ebook> {
        EpubManifestIter {
            ctx: self.ctx,
            iter: self.manifest.iter().enumerate(),
        }
    }

    /// The cover image [entry](EpubManifestEntry), if present.
    #[doc = doc::inherent!(Manifest, cover_image)]
    ///
    pub fn cover_image(&self) -> Option<EpubManifestEntry<'ebook>> {
        self.by_property(opf::COVER_IMAGE).next().or_else(|| {
            // Fallback to EPUB 2 cover image, if present
            self.metadata
                .epub2_cover_image_id()
                .and_then(|id| self.by_id(id))
        })
    }

    /// Returns an iterator over all image [entries](EpubManifestEntry) in the manifest.
    #[doc = doc::inherent!(Manifest, images)]
    pub fn images(&self) -> impl Iterator<Item = EpubManifestEntry<'ebook>> + 'ebook {
        self.by_kind(ResourceKind::IMAGE)
    }

    /// Returns an iterator over JavaScript [entries](EpubManifestEntry) in the manifest.
    #[doc = doc::inherent!(Manifest, scripts)]
    pub fn scripts(&self) -> impl Iterator<Item = EpubManifestEntry<'ebook>> + 'ebook {
        self.by_kind(SCRIPTS_MIME)
    }

    /// Returns an iterator over CSS stylesheet [entries](EpubManifestEntry) in the manifest.
    #[doc = doc::inherent!(Manifest, styles)]
    pub fn styles(&self) -> impl Iterator<Item = EpubManifestEntry<'ebook>> + 'ebook {
        self.by_kind(mime::CSS)
    }

    /// Returns an iterator over all font [entries](EpubManifestEntry) in the manifest,
    /// including legacy font MIMEs (e.g., `application/font-woff`).
    #[doc = doc::inherent!(Manifest, fonts)]
    pub fn fonts(&self) -> impl Iterator<Item = EpubManifestEntry<'ebook>> + 'ebook {
        self.iter()
            // Filtering is preferred over `by_kind(ResourceKind::FONT)`
            // as that method retrieves all entries whose MIME match `font/*`.
            // > older EPUB-compatible font types start with `application/*`
            .filter(|entry| entry.kind().is_font())
    }

    /// Returns an iterator over all audio [entries](EpubManifestEntry) in the manifest.
    #[doc = doc::inherent!(Manifest, audio)]
    pub fn audio(&self) -> impl Iterator<Item = EpubManifestEntry<'ebook>> + 'ebook {
        self.by_kind(ResourceKind::AUDIO)
    }

    /// Returns an iterator over all video [entries](EpubManifestEntry) in the manifest.
    #[doc = doc::inherent!(Manifest, video)]
    pub fn video(&self) -> impl Iterator<Item = EpubManifestEntry<'ebook>> + 'ebook {
        self.by_kind(ResourceKind::VIDEO)
    }

    /// Returns an iterator over all "readable content" [entries](EpubManifestEntry)
    /// in the manifest.
    #[doc = doc::inherent!(Manifest, readable_content)]
    pub fn readable_content(&self) -> impl Iterator<Item = EpubManifestEntry<'ebook>> + 'ebook {
        self.by_kind(READABLE_CONTENT_MIME)
    }

    /// Returns an iterator over all [entries](ManifestEntry) in the
    /// manifest whose resource kind matches the specified [`ResourceKind`] via the [`Many`] trait.
    #[doc = doc::inherent!(Manifest, by_kind)]
    pub fn by_kind(
        &self,
        kind: impl Many<ResourceKind<'ebook>>,
    ) -> impl Iterator<Item = EpubManifestEntry<'ebook>> + 'ebook {
        let targets = kind.iter_many().repeatable();
        let ctx = self.ctx;

        self.manifest
            .iter()
            .enumerate()
            .filter(move |(_, (_, data))| {
                let kind = ResourceKind::from(&*data.media_type);

                targets.repeat_once().any(|target| {
                    if target.is_unspecified() {
                        // If the kind is unspecified, get the maintype as a "catch-all"
                        target.maintype().eq_ignore_ascii_case(kind.maintype())
                    } else {
                        target.as_str().eq_ignore_ascii_case(kind.as_str())
                    }
                })
            })
            .map(move |(i, (id, data))| ctx.create_entry(i, id, data))
    }
}

impl Sealed for EpubManifest<'_> {}

#[allow(refining_impl_trait)]
impl<'ebook> Manifest<'ebook> for EpubManifest<'ebook> {
    fn len(&self) -> usize {
        self.len()
    }

    fn iter(&self) -> EpubManifestIter<'ebook> {
        self.iter()
    }

    fn cover_image(&self) -> Option<EpubManifestEntry<'ebook>> {
        self.cover_image()
    }

    fn images(&self) -> impl Iterator<Item = EpubManifestEntry<'ebook>> + 'ebook {
        self.images()
    }

    fn scripts(&self) -> impl Iterator<Item = EpubManifestEntry<'ebook>> + 'ebook {
        self.scripts()
    }

    fn styles(&self) -> impl Iterator<Item = EpubManifestEntry<'ebook>> + 'ebook {
        self.styles()
    }

    fn fonts(&self) -> impl Iterator<Item = EpubManifestEntry<'ebook>> + 'ebook {
        self.fonts()
    }

    fn audio(&self) -> impl Iterator<Item = EpubManifestEntry<'ebook>> + 'ebook {
        self.audio()
    }

    fn video(&self) -> impl Iterator<Item = EpubManifestEntry<'ebook>> + 'ebook {
        self.video()
    }

    fn readable_content(&self) -> impl Iterator<Item = EpubManifestEntry<'ebook>> + 'ebook {
        self.readable_content()
    }

    fn by_kind(
        &self,
        kind: impl Many<ResourceKind<'ebook>>,
    ) -> impl Iterator<Item = EpubManifestEntry<'ebook>> + 'ebook {
        self.by_kind(kind)
    }
}

impl Debug for EpubManifest<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EpubManifest")
            .field("data", self.manifest)
            .finish_non_exhaustive()
    }
}

impl PartialEq for EpubManifest<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.manifest == other.manifest
    }
}

impl<'ebook> IntoIterator for &EpubManifest<'ebook> {
    type Item = EpubManifestEntry<'ebook>;
    type IntoIter = EpubManifestIter<'ebook>;

    fn into_iter(self) -> EpubManifestIter<'ebook> {
        self.iter()
    }
}

impl<'ebook> IntoIterator for EpubManifest<'ebook> {
    type Item = EpubManifestEntry<'ebook>;
    type IntoIter = EpubManifestIter<'ebook>;

    fn into_iter(self) -> EpubManifestIter<'ebook> {
        self.iter()
    }
}

/// An iterator over all the [entries](EpubManifestEntry) contained within an [`EpubManifest`].
pub struct EpubManifestIter<'ebook> {
    ctx: EpubManifestContext<'ebook>,
    iter: Enumerate<HashMapIter<'ebook, String, EpubManifestEntryData>>,
}

impl<'ebook> Iterator for EpubManifestIter<'ebook> {
    type Item = EpubManifestEntry<'ebook>;

    fn next(&mut self) -> Option<Self::Item> {
        self.iter
            .next()
            .map(|(i, (id, data))| self.ctx.create_entry(i, id, data))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.iter.size_hint()
    }
}

impl DoubleEndedIterator for EpubManifestIter<'_> {
    fn next_back(&mut self) -> Option<Self::Item> {
        self.iter
            .next_back()
            .map(|(i, (id, data))| self.ctx.create_entry(i, id, data))
    }
}

impl ExactSizeIterator for EpubManifestIter<'_> {
    fn len(&self) -> usize {
        self.iter.len()
    }
}

impl FusedIterator for EpubManifestIter<'_> {}

/// A [`ManifestEntry`] contained within an [`EpubManifest`], encompassing
/// resource-related metadata.
#[derive(Copy, Clone)]
pub struct EpubManifestEntry<'ebook> {
    ctx: EpubManifestContext<'ebook>,
    index: usize,
    id: &'ebook str,
    data: &'ebook EpubManifestEntryData,
}

impl<'ebook> EpubManifestEntry<'ebook> {
    /// The index (0-based) of an entry within the [`EpubManifest`].
    pub fn index(&self) -> usize {
        self.index
    }

    /// The unique `id` of an entry within the [`EpubManifest`].
    pub fn id(&self) -> &'ebook str {
        self.id
    }

    /// The resolved absolute percent-encoded `href`,
    /// pointing to the location of the associated resource.
    pub fn href(&self) -> Href<'ebook> {
        Href::new(self.data.href.absolute())
    }

    /// The raw (relative) `href`,
    /// pointing to the location of the associated resource.
    pub fn href_raw(&self) -> Href<'ebook> {
        Href::new(self.data.href.original())
    }

    /// The **non-capitalized** `MIME` identifying the media type of
    /// the resource referenced by [`Self::href`].
    pub fn media_type(&self) -> &'ebook str {
        &self.data.media_type
    }

    /// The SMIL media overlay of an entry providing pre-recorded narration
    /// for the associated content.
    /// Returns [`None`] if there is no media overlay available.
    pub fn media_overlay(&self) -> Option<Self> {
        self.data
            .media_overlay
            .as_deref()
            .and_then(|media_overlay| self.ctx.by_id(media_overlay))
    }

    /// The fallback of an entry when an application does not support or cannot render
    /// the associated content.
    /// Returns [`None`] if there is no fallback available.
    pub fn fallback(&self) -> Option<Self> {
        self.data
            .fallback
            .as_deref()
            .and_then(|fallback| self.ctx.by_id(fallback))
            // Disallow self-references
            .filter(|entry| !std::ptr::eq(self.data, entry.data))
    }

    /// Returns an iterator over **all** fallback manifest entries,
    /// stopping when there are no available fallbacks or if there’s a cycle.
    pub fn fallbacks(&self) -> impl Iterator<Item = Self> + 'ebook {
        let mut cycle = HashSet::new();
        cycle.insert(std::ptr::from_ref(self.data));

        std::iter::successors(self.fallback(), move |entry| {
            entry.fallback().filter(|entry| cycle.insert(entry.data))
        })
    }

    /// The [`Properties`] associated with a manifest entry.
    pub fn properties(&self) -> &'ebook Properties {
        &self.data.properties
    }

    /// All additional XML [`Attributes`].
    pub fn attributes(&self) -> &'ebook Attributes {
        &self.data.attributes
    }

    /// Complementary refinement metadata entries.
    pub fn refinements(&self) -> EpubRefinements<'ebook> {
        self.ctx
            .meta_ctx
            .create_refinements(Some(self.id), &self.data.refinements)
    }

    /// The underlying [`Resource`] a manifest entry points to.
    #[doc = doc::inherent!(ManifestEntry, resource)]
    pub fn resource(&self) -> Resource<'ebook> {
        Resource::new(self.media_type(), self.data.href.absolute())
    }

    /// The [`ResourceKind`] a manifest entry represents,
    /// such as `XHTML`, `PNG`, `CSS`, etc.
    #[doc = doc::inherent!(ManifestEntry, kind)]
    pub fn kind(&self) -> ResourceKind<'ebook> {
        self.media_type().into()
    }

    /// returning the total number of bytes written on success.
    #[doc = doc::inherent!(ManifestEntry, copy_bytes)]
    pub fn copy_bytes(&self, writer: &mut impl Write) -> ArchiveResult<u64> {
        self.ctx.resource.copy_bytes(&self.resource(), writer)
    }

    /// Returns the associated content as a [`String`].
    #[doc = doc::inherent!(ManifestEntry, read_str)]
    pub fn read_str(&self) -> ArchiveResult<String> {
        ManifestEntry::read_str(self)
    }

    /// Returns the uncompressed resource bytes.
    #[doc = doc::inherent!(ManifestEntry, read_bytes)]
    pub fn read_bytes(&self) -> ArchiveResult<Vec<u8>> {
        let ResourceProvider::Archive(archive) = self.ctx.resource;
        archive.bytes(&self.resource())
    }
}

impl Sealed for EpubManifestEntry<'_> {}

impl<'ebook> ManifestEntry<'ebook> for EpubManifestEntry<'ebook> {
    fn resource(&self) -> Resource<'ebook> {
        self.resource()
    }

    fn kind(&self) -> ResourceKind<'ebook> {
        self.kind()
    }

    fn copy_bytes(&self, writer: &mut impl Write) -> ArchiveResult<u64> {
        self.copy_bytes(writer)
    }
}

impl<'ebook> From<EpubManifestEntry<'ebook>> for Resource<'ebook> {
    fn from(entry: EpubManifestEntry<'ebook>) -> Self {
        entry.resource()
    }
}

impl Debug for EpubManifestEntry<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EpubManifestEntry")
            .field("id", &self.id)
            .field("data", self.data)
            .finish_non_exhaustive()
    }
}

impl PartialEq for EpubManifestEntry<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id && self.data == other.data
    }
}
