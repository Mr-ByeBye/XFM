// XFMBook, modified from rbook 0.7.13 by Devin Sterling (Apache-2.0).
//! EPUB-specific spine content.

use crate::ebook::element::{Attributes, AttributesData, Properties, PropertiesData};
use crate::ebook::resource::Resource;
use crate::ebook::spine::{PageDirection, Spine, SpineEntry};
use crate::epub::manifest::{EpubManifestContext, EpubManifestEntry};
use crate::epub::metadata::{EpubRefinements, EpubRefinementsData};
use crate::epub::package::EpubPackageMetaContext;
use crate::util::{Sealed, doc};
use std::fmt::Debug;
use std::iter::FusedIterator;

////////////////////////////////////////////////////////////////////////////////
// PRIVATE API

#[derive(Debug, PartialEq)]
pub(super) struct EpubSpineData {
    pub(super) page_direction: PageDirection,
    pub(super) entries: Vec<EpubSpineEntryData>,
}

impl EpubSpineData {
    pub(super) fn new(page_direction: PageDirection, entries: Vec<EpubSpineEntryData>) -> Self {
        Self {
            page_direction,
            entries,
        }
    }

    pub(super) fn bind(&mut self, manifest: &super::manifest::EpubManifestData) {
        // 最终清单固定后才绑定下标, 允许无效引用保留原文用于报错
        for item in &mut self.entries {
            if let SpineRef::Missing(id) = &item.idref
                && let Some(i) = manifest.entries.get_index_of(id.as_ref())
            {
                item.idref = SpineRef::Index(i);
            }
        }
    }
    pub(super) fn empty() -> Self {
        Self {
            page_direction: PageDirection::Default,
            entries: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum SpineRef {
    Index(usize),
    Missing(Box<str>),
}
#[derive(Clone, Debug, PartialEq)]
pub(super) struct EpubSpineEntryData {
    pub(super) idref: SpineRef,
    pub(super) linear: bool,
    pub(super) extra: Option<Box<Extra>>,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Extra {
    pub(super) id: Option<String>,

    pub(super) properties: PropertiesData,
    pub(super) attributes: AttributesData,
    pub(super) refinements: EpubRefinementsData,
}
impl std::ops::Deref for EpubSpineEntryData {
    type Target = Extra;
    fn deref(&self) -> &Extra {
        static EMPTY: std::sync::LazyLock<Extra> = std::sync::LazyLock::new(Extra::default);
        self.extra.as_deref().unwrap_or_else(|| &EMPTY)
    }
}

#[derive(Copy, Clone)]
pub(super) struct EpubSpineContext<'ebook> {
    manifest_ctx: EpubManifestContext<'ebook>,
    meta_ctx: EpubPackageMetaContext<'ebook>,
}

impl<'ebook> EpubSpineContext<'ebook> {
    pub(super) fn new(
        manifest_ctx: EpubManifestContext<'ebook>,
        meta_ctx: EpubPackageMetaContext<'ebook>,
    ) -> Self {
        Self {
            manifest_ctx,
            meta_ctx,
        }
    }

    pub(super) fn create_entry(
        self,
        data: &'ebook EpubSpineEntryData,
        index: usize,
    ) -> EpubSpineEntry<'ebook> {
        EpubSpineEntry {
            ctx: self,
            data,
            index,
        }
    }
}

////////////////////////////////////////////////////////////////////////////////
// PUBLIC API

/// The [`Spine`] of an [`Epub`](crate::Epub), accessible via [`Epub::spine`](super::Epub::spine).
#[derive(Copy, Clone)]
pub struct EpubSpine<'ebook> {
    ctx: EpubSpineContext<'ebook>,
    spine: &'ebook EpubSpineData,
}

impl<'ebook> EpubSpine<'ebook> {
    pub(super) fn new(
        manifest_ctx: EpubManifestContext<'ebook>,
        meta_ctx: EpubPackageMetaContext<'ebook>,
        spine: &'ebook EpubSpineData,
    ) -> Self {
        Self {
            ctx: EpubSpineContext::new(manifest_ctx, meta_ctx),
            spine,
        }
    }

    /// Returns the [`EpubSpineEntry`] matching the given `id`, or [`None`] if not found.
    pub fn by_id(&self, id: &str) -> Option<EpubSpineEntry<'ebook>> {
        self.spine
            .entries
            .iter()
            .enumerate()
            .find(|(_, data)| data.id.as_deref() == Some(id))
            .map(|(i, data)| self.ctx.create_entry(data, i))
    }

    /// Returns an iterator over all entries matching the given `idref`.
    pub fn by_idref(
        &self,
        idref: &'ebook str,
    ) -> impl Iterator<Item = EpubSpineEntry<'ebook>> + 'ebook {
        let ctx = self.ctx;

        self.spine
            .entries
            .iter()
            .enumerate()
            .map(move |(i, data)| ctx.create_entry(data, i))
            .filter(move |entry| entry.idref() == idref)
    }

    /// The [`PageDirection`] hint, indicating how readable content flows.
    #[doc = doc::inherent!(Spine, page_direction)]
    pub fn page_direction(&self) -> PageDirection {
        self.spine.page_direction
    }

    /// The total number of [entries](EpubSpineEntry) that makes up the spine.
    #[doc = doc::inherent!(Spine, len)]
    pub fn len(&self) -> usize {
        self.spine.entries.len()
    }

    /// Returns `true` if there are no [entries](EpubSpineEntry).
    #[doc = doc::inherent!(Spine, is_empty)]
    pub fn is_empty(&self) -> bool {
        Spine::is_empty(self)
    }

    /// Returns the associated [`EpubSpineEntry`] if the given `index` is less than
    /// [`Self::len`], otherwise [`None`].
    #[doc = doc::inherent!(Spine, get)]
    pub fn get(&self, index: usize) -> Option<EpubSpineEntry<'ebook>> {
        self.spine
            .entries
            .get(index)
            .map(|data| self.ctx.create_entry(data, index))
    }

    /// Returns an iterator over all [entries](EpubSpineEntry) within
    /// the spine in canonical order.
    #[doc = doc::inherent!(Spine, iter)]
    pub fn iter(&self) -> EpubSpineIter<'ebook> {
        EpubSpineIter {
            ctx: self.ctx,
            iter: self.spine.entries.iter().enumerate(),
        }
    }
}

impl Sealed for EpubSpine<'_> {}

#[allow(refining_impl_trait)]
impl<'ebook> Spine<'ebook> for EpubSpine<'ebook> {
    fn page_direction(&self) -> PageDirection {
        self.page_direction()
    }

    fn len(&self) -> usize {
        self.len()
    }

    fn get(&self, order: usize) -> Option<EpubSpineEntry<'ebook>> {
        self.get(order)
    }

    fn iter(&self) -> EpubSpineIter<'ebook> {
        self.iter()
    }
}

impl Debug for EpubSpine<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EpubSpine")
            .field("data", self.spine)
            .finish_non_exhaustive()
    }
}

impl PartialEq for EpubSpine<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.spine == other.spine
    }
}

impl<'ebook> IntoIterator for &EpubSpine<'ebook> {
    type Item = EpubSpineEntry<'ebook>;
    type IntoIter = EpubSpineIter<'ebook>;

    fn into_iter(self) -> EpubSpineIter<'ebook> {
        self.iter()
    }
}

impl<'ebook> IntoIterator for EpubSpine<'ebook> {
    type Item = EpubSpineEntry<'ebook>;
    type IntoIter = EpubSpineIter<'ebook>;

    fn into_iter(self) -> EpubSpineIter<'ebook> {
        self.iter()
    }
}

/// An iterator over all the [entries](EpubSpineEntry) contained within [`EpubSpine`].
pub struct EpubSpineIter<'ebook> {
    ctx: EpubSpineContext<'ebook>,
    iter: std::iter::Enumerate<std::slice::Iter<'ebook, EpubSpineEntryData>>,
}

impl<'ebook> Iterator for EpubSpineIter<'ebook> {
    type Item = EpubSpineEntry<'ebook>;

    fn next(&mut self) -> Option<Self::Item> {
        self.iter
            .next()
            .map(|(i, data)| self.ctx.create_entry(data, i))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.iter.size_hint()
    }
}

impl DoubleEndedIterator for EpubSpineIter<'_> {
    fn next_back(&mut self) -> Option<Self::Item> {
        self.iter
            .next_back()
            .map(|(i, data)| self.ctx.create_entry(data, i))
    }
}

impl ExactSizeIterator for EpubSpineIter<'_> {
    fn len(&self) -> usize {
        self.iter.len()
    }
}

impl FusedIterator for EpubSpineIter<'_> {}

/// A [`SpineEntry`] contained within an [`EpubSpine`], encompassing associated metadata.
#[derive(Copy, Clone)]
pub struct EpubSpineEntry<'ebook> {
    ctx: EpubSpineContext<'ebook>,
    data: &'ebook EpubSpineEntryData,
    index: usize,
}

impl<'ebook> EpubSpineEntry<'ebook> {
    /// The unique ID of a spine entry.
    pub fn id(&self) -> Option<&'ebook str> {
        self.data.id.as_deref()
    }

    /// The unique ID reference to an [`EpubManifestEntry`] in the
    /// [`EpubManifest`](super::EpubManifest).
    pub fn idref(&self) -> &'ebook str {
        match &self.data.idref {
            SpineRef::Index(i) => self.ctx.manifest_ctx.at(*i).map_or("", |item| item.id()),
            SpineRef::Missing(id) => id,
        }
    }

    /// Returns `true` if a spine entry’s `linear` attribute is `yes`
    /// (or is not specified).
    pub fn is_linear(&self) -> bool {
        self.data.linear
    }

    /// The [`Properties`] associated with a spine entry.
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
            .create_refinements(self.id(), &self.data.refinements)
    }

    /// The canonical order of an entry (`0 = first entry`).
    #[doc = doc::inherent!(SpineEntry, order)]
    pub fn order(&self) -> usize {
        self.index
    }

    /// The [`EpubManifestEntry`] associated with a [`EpubSpineEntry`].
    #[doc = doc::inherent!(SpineEntry, manifest_entry)]
    pub fn manifest_entry(&self) -> Option<EpubManifestEntry<'ebook>> {
        match self.data.idref {
            SpineRef::Index(i) => self.ctx.manifest_ctx.at(i),
            SpineRef::Missing(_) => None,
        }
    }

    /// The textual [`Resource`] intended for end-user reading an entry points to.
    #[doc = doc::inherent!(SpineEntry, resource)]
    pub fn resource(&self) -> Option<Resource<'ebook>> {
        SpineEntry::resource(self)
    }
}

impl Sealed for EpubSpineEntry<'_> {}

#[allow(refining_impl_trait)]
impl<'ebook> SpineEntry<'ebook> for EpubSpineEntry<'ebook> {
    fn order(&self) -> usize {
        self.order()
    }

    fn manifest_entry(&self) -> Option<EpubManifestEntry<'ebook>> {
        self.manifest_entry()
    }
}

impl Debug for EpubSpineEntry<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EpubSpineEntry")
            .field("data", self.data)
            .finish_non_exhaustive()
    }
}

impl PartialEq for EpubSpineEntry<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.data == other.data
    }
}
