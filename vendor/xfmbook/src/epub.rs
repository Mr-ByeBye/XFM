// XFMBook, modified from rbook 0.7.13 by Devin Sterling (Apache-2.0).

mod archive;
mod consts;
pub mod errors;
pub mod manifest;
pub mod metadata;
pub mod package;
mod parser;
pub mod spine;
pub mod toc;

use crate::ebook::Ebook;
use crate::ebook::archive::{Archive, ResourceProvider};
use crate::ebook::errors::{ArchiveResult, EbookResult};
use crate::ebook::resource::{Resource, ResourceKey};
use crate::epub::archive::EpubArchive;
use crate::epub::manifest::{EpubManifest, EpubManifestData};
use crate::epub::metadata::{EpubMetadata, EpubMetadataData, EpubVersion};
use crate::epub::package::{EpubPackage, EpubPackageData};
use crate::epub::parser::{EpubParseConfig, EpubParser};
use crate::epub::spine::{EpubSpine, EpubSpineData};
use crate::epub::toc::{EpubToc, EpubTocData};
use crate::util::{Sealed, doc, uri};
use std::borrow::Cow;
use std::io::Write;

/// [`Ebook`]: Electronic Publication (EPUB)
#[derive(Debug)]
pub struct Epub {
    archive: EpubArchive,
    package: EpubPackageData,
    metadata: EpubMetadataData,
    manifest: EpubManifestData,
    spine: EpubSpineData,
    toc: EpubTocData,
}

impl Epub {
    /// Returns a builder to open an [`Epub`] with specific options.
    pub fn options() -> EpubOpenOptions {
        EpubOpenOptions::new()
    }

    /// Parse an EPUB from an application-provided resource source.
    pub fn from_source(source: impl BookSource) -> EbookResult<Self> {
        Self::options().from_source(source)
    }

    /// The package, encompassing `<package>` element data.
    pub fn package(&self) -> EpubPackage<'_> {
        EpubPackage::new(&self.package)
    }

    /// Data associated with an [`Epub`], such as
    /// [title](EpubMetadata::title) and [author](EpubMetadata::creators) information.
    #[doc = doc::inherent!(Ebook, metadata)]
    pub fn metadata(&self) -> EpubMetadata<'_> {
        EpubMetadata::new(&self.package, &self.metadata)
    }

    /// The [`EpubManifest`], encompassing the publication [`resources`](Resource)
    /// contained within an [`Epub`].
    #[doc = doc::inherent!(Ebook, manifest)]
    pub fn manifest(&self) -> EpubManifest<'_> {
        EpubManifest::new(
            ResourceProvider::Archive(&self.archive),
            (&self.package).into(),
            &self.manifest,
            &self.metadata,
        )
    }

    /// The [`EpubSpine`], encompassing the canonical reading-order sequence.
    #[doc = doc::inherent!(Ebook, spine)]
    pub fn spine(&self) -> EpubSpine<'_> {
        EpubSpine::new(self.manifest().into(), (&self.package).into(), &self.spine)
    }

    /// The table of contents ([`EpubToc`]), encompassing navigation points
    /// (e.g., landmarks, guide, page list).
    #[doc = doc::inherent!(Ebook, toc)]
    pub fn toc(&self) -> EpubToc<'_> {
        EpubToc::new(self.manifest().into(), &self.toc)
    }

    /// Returns `true` if the given [`Resource`] exists.
    #[doc = doc::inherent!(Ebook, contains_resource)]
    pub fn contains_resource<'a>(&self, resource: impl Into<Resource<'a>>) -> bool {
        Ebook::contains_resource(self, resource)
    }

    /// Returns `Ok(true)` if the given [`Resource`] exists.
    #[doc = doc::inherent!(Ebook, try_contains_resource)]
    pub fn try_contains_resource<'a>(
        &self,
        resource: impl Into<Resource<'a>>,
    ) -> ArchiveResult<bool> {
        self.archive
            .contains_resource_decoded(&self.transform_resource(&resource.into()))
    }

    /// returning the total number of bytes written on success.
    #[doc = doc::inherent!(Ebook, copy_resource)]
    pub fn copy_resource<'a>(
        &self,
        resource: impl Into<Resource<'a>>,
        writer: &mut impl Write,
    ) -> ArchiveResult<u64> {
        self.archive
            .copy_resource_decoded(&self.transform_resource(&resource.into()), writer)
    }

    /// Returns the content of a [`Resource`] as a string.
    #[doc = doc::inherent!(Ebook, read_resource_str)]
    pub fn read_resource_str<'a>(
        &self,
        resource: impl Into<Resource<'a>>,
    ) -> ArchiveResult<String> {
        Ebook::read_resource_str(self, resource)
    }

    /// Returns the uncompressed resource bytes.
    #[doc = doc::inherent!(Ebook, read_resource_bytes)]
    pub fn read_resource_bytes<'a>(
        &self,
        resource: impl Into<Resource<'a>>,
    ) -> ArchiveResult<Vec<u8>> {
        Ebook::read_resource_bytes(self, resource)
    }

    //////////////////////////////////
    // PRIVATE API

    fn transform_resource<'a>(&self, resource: &'a Resource<'a>) -> Cow<'a, Resource<'a>> {
        let ResourceKey::Value(original) = resource.key() else {
            return Cow::Borrowed(resource);
        };

        // Remove fragment/query
        let path = uri::path(original);
        // Decoding must happen first before path normalization
        let decoded_path = uri::decode(path);
        let normalized = if decoded_path.starts_with(uri::SEPARATOR) {
            uri::normalize(&decoded_path)
        } else {
            uri::resolve(&self.package().directory().decode(), &decoded_path)
        };

        if let Cow::Owned(normalized) = normalized {
            // Input is not normalized
            Cow::Owned(Resource::from(normalized))
        } else if let Cow::Owned(decoded) = decoded_path {
            // Input is normalized, not decoded
            Cow::Owned(Resource::from(decoded))
        } else if original.len() != path.len() {
            // Input has a query/fragment that should be removed
            Cow::Owned(Resource::from(path))
        } else {
            // Input is already decoded, normalized, and has no query/fragment
            Cow::Borrowed(resource)
        }
    }

    fn parse(config: &EpubParseConfig, archive: Box<dyn Archive>) -> EbookResult<Self> {
        let archive = EpubArchive::new(archive);
        let data = EpubParser::new(config, &archive).parse()?;

        Ok(Self {
            archive,
            package: data.package,
            metadata: data.metadata,
            manifest: data.manifest,
            spine: data.spine,
            toc: data.toc,
        })
    }
}

impl Sealed for Epub {}

#[allow(refining_impl_trait)]
impl Ebook for Epub {
    fn metadata(&self) -> EpubMetadata<'_> {
        self.metadata()
    }

    fn manifest(&self) -> EpubManifest<'_> {
        self.manifest()
    }

    fn spine(&self) -> EpubSpine<'_> {
        self.spine()
    }

    fn toc(&self) -> EpubToc<'_> {
        self.toc()
    }

    fn try_contains_resource<'a>(&self, resource: impl Into<Resource<'a>>) -> ArchiveResult<bool> {
        self.try_contains_resource(resource)
    }

    fn copy_resource<'a>(
        &self,
        resource: impl Into<Resource<'a>>,
        mut writer: &mut impl Write,
    ) -> ArchiveResult<u64> {
        self.copy_resource(resource, &mut writer)
    }
}

impl PartialEq for Epub {
    fn eq(&self, other: &Self) -> bool {
        self.package == other.package
            && self.metadata() == other.metadata()
            && self.manifest() == other.manifest()
            && self.spine() == other.spine()
            && self.toc() == other.toc()
    }
}

/// Configuration to open an [`Epub`] from a source.
#[derive(Clone, Debug, Default)]
pub struct EpubOpenOptions(EpubParseConfig);

impl EpubOpenOptions {
    /// Creates a new builder with default options.
    pub fn new() -> Self {
        Self(EpubParseConfig::default())
    }
    /// Apply these parsing options to the caller's resource provider.
    pub fn from_source(&self, source: impl BookSource) -> EbookResult<Epub> {
        Epub::parse(&self.0, Box::new(Source(source)))
    }

    //////////////////////////////////
    // BUILDING

    /// Prefer a specific Table of Contents variant (e.g., EPUB 2 NCX).
    pub fn preferred_toc(&mut self, version: EpubVersion) -> &mut Self {
        self.0.preferred_toc = version.as_major();
        self
    }

    /// Retain **both** EPUB 2 and 3-specific information.
    pub fn retain_variants(&mut self, retain: bool) -> &mut Self {
        self.0.retain_variants = retain;
        self
    }

    /// Enable strict EPUB format checks.
    /// - Has an [**identifier**](EpubMetadata::identifier).
    /// - Has a [**title**](EpubMetadata::title).
    /// - Has a primary [**language**](EpubMetadata::language).
    /// - Has a [**version**](EpubMetadata::version) where `2.0 <= version < 4.0`.
    /// - Has a [**table of contents**](EpubToc::contents).
    /// - Elements (e.g., `item`, `itemref`) have their required attributes present.
    pub fn strict(&mut self, strict: bool) -> &mut Self {
        self.0.strict = strict;
        self
    }

    /// When set to `true`, all parsing for [`EpubMetadata`] is skipped.
    /// This is useful as a *speed and space optimization*
    /// when all metadata-related info (e.g., title, author, etc.) is not required.
    pub fn skip_metadata(&mut self, skip: bool) -> &mut Self {
        self.0.parse_metadata = !skip;
        self
    }

    /// When set to `true`, all parsing for [`EpubManifest`] is skipped.
    /// This is useful as a *speed and space optimization*
    /// when all manifest-related info is not required.
    pub fn skip_manifest(&mut self, skip: bool) -> &mut Self {
        self.0.parse_manifest = !skip;
        self
    }

    /// When set to `true`, all parsing for [`EpubSpine`] is skipped.
    /// This is useful as a *speed and space optimization*
    /// when all spine-related info is not required.
    pub fn skip_spine(&mut self, skip: bool) -> &mut Self {
        self.0.parse_spine = !skip;
        self
    }

    /// When set to `true`, all parsing for [`EpubToc`] is skipped
    /// (e.g., toc, guide, landmarks, etc.).
    /// This is useful as a *speed and space optimization*
    /// when all ToC-related info is not required.
    pub fn skip_toc(&mut self, skip: bool) -> &mut Self {
        self.0.parse_toc = !skip;
        self
    }
}
/// Read-only access to decoded, package-relative resource names.
pub trait BookSource: Send + Sync + 'static {
    /// Check an entry without reading it.
    fn contains(&self, name: &str) -> bool;
    /// Return the verified contents within the caller's limits.
    fn load(&self, name: &str) -> std::io::Result<Vec<u8>>;
}
struct Source<S>(S);
impl<S: BookSource> Archive for Source<S> {
    fn contains_resource(&self, resource: &Resource) -> ArchiveResult<bool> {
        Ok(self
            .0
            .contains(crate::ebook::archive::extract_resource_path(resource)?))
    }
    fn bytes(&self, resource: &Resource) -> ArchiveResult<Vec<u8>> {
        let name = crate::ebook::archive::extract_resource_path(resource)?;
        let err = |source| crate::ebook::errors::ArchiveError::CannotRead {
            source,
            resource: resource.as_static(),
        };
        self.0.load(name).map_err(err)
    }
}

// 保留原始 href. 通常相对路径就是绝对路径的后缀, 只有规范化改变后缀时才追加原文
#[derive(Clone, Debug, Default, PartialEq)]
struct PackedHref {
    text: Box<str>,
    end: u32,
    raw: u32,
}
impl PackedHref {
    fn new(mut absolute: String, source: String) -> Self {
        // 结构文件累计最多 16 MiB, 路径编码后仍可由 u32 表示
        let end = absolute.len();
        let raw = if absolute.ends_with(&source) {
            end - source.len()
        } else {
            absolute.push_str(&source);
            end
        };
        Self {
            text: absolute.into_boxed_str(),
            end: end as u32,
            raw: raw as u32,
        }
    }
    fn absolute(&self) -> &str {
        &self.text[..self.end as usize]
    }
    fn original(&self) -> &str {
        &self.text[self.raw as usize..]
    }
}
#[test]
fn inspect_layout() {
    println!(
        "manifest={} spine={} toc={}",
        std::mem::size_of::<manifest::EpubManifestEntryData>(),
        std::mem::size_of::<spine::EpubSpineEntryData>(),
        std::mem::size_of::<toc::EpubTocEntryData>()
    );
    assert!(std::mem::size_of::<manifest::EpubManifestEntryData>() <= 80);
    assert!(std::mem::size_of::<spine::EpubSpineEntryData>() <= 48);
    assert!(std::mem::size_of::<toc::EpubTocEntryData>() <= 136);
}
