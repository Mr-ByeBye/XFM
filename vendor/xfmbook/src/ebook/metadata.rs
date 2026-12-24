// XFMBook, modified from rbook 0.7.13 by Devin Sterling (Apache-2.0).
//! Format-agnostic [`Metadata`]-related content.

pub mod datetime;

use crate::util::Sealed;
use std::fmt::Display;
use std::hash::Hash;

/// The metadata of an [`Ebook`](super::Ebook), encompassing detailed information,
/// such as the [`Version`], [`Title`], and [`Identifier`].
pub trait Metadata<'ebook>: Sealed {
    /// The version of an [`ebook's`](super::Ebook) format in the form of a string.
    fn version_str(&self) -> Option<&'ebook str>;

    /// The version of an [`Ebook`](super::Ebook).
    fn version(&self) -> Option<Version>;

    /// The publication date; when an [`Ebook`](super::Ebook) was published.
    fn published(&self) -> Option<datetime::DateTime>;

    /// The last modified date; when an [`Ebook`](super::Ebook) was last modified.
    fn modified(&self) -> Option<datetime::DateTime>;

    /// The main unique [`Identifier`] of an [`Ebook`](super::Ebook).
    fn identifier(&self) -> Option<impl Identifier<'ebook> + 'ebook>;

    /// Returns an iterator over **all** [identifiers](Identifier)
    /// by [`order`](MetaEntry::order).
    fn identifiers(&self) -> impl Iterator<Item = impl Identifier<'ebook> + 'ebook> + 'ebook;

    /// The main [`Language`] with an [`order`](MetaEntry::order) of `0`.
    fn language(&self) -> Option<impl Language<'ebook> + 'ebook>;

    /// Returns an iterator over **all** [`Languages`](Language)
    /// by [`order`](MetaEntry::order).
    fn languages(&self) -> impl Iterator<Item = impl Language<'ebook> + 'ebook> + 'ebook;

    /// The main [`Title`].
    fn title(&self) -> Option<impl Title<'ebook> + 'ebook>;

    /// Returns an iterator over **all** [titles](Title)
    /// by [`order`](MetaEntry::order).
    fn titles(&self) -> impl Iterator<Item = impl Title<'ebook> + 'ebook> + 'ebook;

    /// The main description with an [`order`](MetaEntry::order) of `0`.
    fn description(&self) -> Option<impl MetaEntry<'ebook> + 'ebook>;

    /// Returns an iterator over **all** descriptions by [`order`](MetaEntry::order).
    fn descriptions(&self) -> impl Iterator<Item = impl MetaEntry<'ebook> + 'ebook> + 'ebook;

    /// Returns an iterator over **all** [creators](Contributor)
    /// by [`order`](MetaEntry::order).
    fn creators(&self) -> impl Iterator<Item = impl Contributor<'ebook> + 'ebook> + 'ebook;

    /// Returns an iterator over **all** [contributors](Contributor)
    /// by [`order`](MetaEntry::order).
    fn contributors(&self) -> impl Iterator<Item = impl Contributor<'ebook> + 'ebook> + 'ebook;

    /// Returns an iterator over **all** [publishers](Contributor)
    /// by [`order`](MetaEntry::order).
    fn publishers(&self) -> impl Iterator<Item = impl Contributor<'ebook> + 'ebook> + 'ebook;

    /// Returns an iterator over **all** generators.
    fn generators(&self) -> impl Iterator<Item = impl MetaEntry<'ebook> + 'ebook> + 'ebook;

    /// Returns an iterator over **all** [tags](Tag)
    /// by [`order`](MetaEntry::order).
    fn tags(&self) -> impl Iterator<Item = impl Tag<'ebook> + 'ebook> + 'ebook;

    /// Returns an iterator over **all** metadata entries.
    fn iter(&self) -> impl Iterator<Item = impl MetaEntry<'ebook> + 'ebook> + 'ebook;
}

/// The scheme of metadata entries, specifying a registry [`source`](Scheme::source)
/// and [`code`](Scheme::code).
#[derive(Copy, Clone, Debug, Hash, PartialEq, Eq)]
pub struct Scheme<'ebook> {
    source: Option<&'ebook str>,
    code: &'ebook str,
}

impl<'ebook> Scheme<'ebook> {
    pub(crate) fn new(source: Option<&'ebook str>, code: &'ebook str) -> Self {
        Self { source, code }
    }

    /// The authority or registry that defines a [`code`](Self::code)
    /// (e.g. `BCP 47`, `BISAC`, `marc:relators`), or [`None`] if unknown.
    pub fn source(&self) -> Option<&'ebook str> {
        self.source
    }

    /// The identification code (e.g., `FIC002000`, `zh-CN`).
    pub fn code(&self) -> &'ebook str {
        self.code
    }
}

/// The language tag, consisting of a [`Scheme`] and [`LanguageKind`].
#[derive(Copy, Clone, Debug, Hash, PartialEq, Eq)]
pub struct LanguageTag<'ebook> {
    scheme: Scheme<'ebook>,
    kind: LanguageKind,
}

impl<'ebook> LanguageTag<'ebook> {
    pub(crate) fn new(code: &'ebook str, kind: LanguageKind) -> Self {
        Self {
            scheme: Scheme::new((kind != LanguageKind::Unknown).then(|| kind.as_str()), code),
            kind,
        }
    }

    /// The [`Scheme`] that identifies the authority and language code.
    pub fn scheme(&self) -> Scheme<'ebook> {
        self.scheme
    }

    /// The language tag scheme kind (e.g., `BCP 47`).
    pub fn kind(&self) -> LanguageKind {
        self.kind
    }
}

/// Alternate script to portray an alternative form of textual content
/// in a different language or script.
pub struct AlternateScript<'ebook> {
    script: &'ebook str,
    tag: LanguageTag<'ebook>,
}

impl<'ebook> AlternateScript<'ebook> {
    pub(crate) fn new(script: &'ebook str, tag: LanguageTag<'ebook>) -> Self {
        Self { script, tag }
    }

    /// The alternate form text value.
    pub fn value(&self) -> &'ebook str {
        self.script
    }

    /// The language tag associated with the alternate form.
    pub fn language(&self) -> LanguageTag<'ebook> {
        self.tag
    }
}

/// A [`Metadata`] entry containing information associated with an [`Ebook`](super::Ebook).
pub trait MetaEntry<'ebook>: Sealed {
    /// The decoded plain text value of an entry.
    fn value(&self) -> &'ebook str;

    /// The (0-based) order/display-sequence of an entry relative to another associated entry.
    fn order(&self) -> usize;

    /// The `file-as` sort key, if present.
    fn file_as(&self) -> Option<&'ebook str>;

    /// Returns an iterator over **all** [`AlternateScript`].
    fn alternate_scripts(&self) -> impl Iterator<Item = AlternateScript<'ebook>> + 'ebook;
}

/// A language that an [`Ebook`](super::Ebook) supports.
pub trait Language<'ebook>: MetaEntry<'ebook> {
    /// The language's scheme, such as `BCP 47`.
    fn scheme(&self) -> Scheme<'ebook>;

    /// The language kind enum.
    fn kind(&self) -> LanguageKind;
}

/// A unique identifier for an [`Ebook`](super::Ebook), such as `ISBN`, `DOI`, and `URL`.
pub trait Identifier<'ebook>: MetaEntry<'ebook> + Eq + Hash {
    /// The identifier’s scheme or [`None`] if unspecified.
    fn scheme(&self) -> Option<Scheme<'ebook>>;
}

/// A title of an [`Ebook`](super::Ebook).
pub trait Title<'ebook>: MetaEntry<'ebook> {
    /// The title’s scheme or [`None`] if unspecified.
    fn scheme(&self) -> Option<Scheme<'ebook>>;

    /// The kind of title.
    fn kind(&self) -> TitleKind;
}

/// A tag that categorizes an [`Ebook`](super::Ebook).
pub trait Tag<'ebook>: MetaEntry<'ebook> {
    /// The tag’s scheme or [`None`] if unspecified.
    fn scheme(&self) -> Option<Scheme<'ebook>>;
}

/// Individuals or organizations that helped with the creation of an [`Ebook`](super::Ebook),
/// such as, `authors`, `illustrators`, and `publishers`.
pub trait Contributor<'ebook>: MetaEntry<'ebook> {
    /// The primary role of a contributor or [`None`] if unspecified.
    fn main_role(&self) -> Option<Scheme<'ebook>>;

    /// Returns an iterator over **all** roles by the order of importance (display sequence).
    fn roles(&self) -> impl Iterator<Item = Scheme<'ebook>> + 'ebook;
}

/// The kind of `language`.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, Hash, PartialEq, Eq)]
pub enum LanguageKind {
    /// `BCP 47`: See <https://www.rfc-editor.org/info/bcp47>.
    Bcp47,
    // ISO639,
    /// An unknown language kind.
    Unknown,
}

impl LanguageKind {
    /// Returns the string form of a [`LanguageKind`].
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Bcp47 => "BCP 47",
            Self::Unknown => "unknown",
        }
    }
}

impl Display for LanguageKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The kind of [`Title`].
#[non_exhaustive]
#[derive(Copy, Clone, Debug, Hash, PartialEq, Eq)]
pub enum TitleKind {
    /// The primary main title.
    Main,
    /// The secondary title (subtitle).
    Subtitle,
    /// A shortened version of the main title.
    Short,
    /// An expanded detailed version of the main title.
    Expanded,
    /// The title of a collection that an [`Ebook`](super::Ebook) belongs.
    Collection,
    /// The title of a particular edition.
    Edition,
    /// An unrecognized title kind.
    Unknown,
}

impl TitleKind {
    const MAIN: &'static str = "main";
    const SUBTITLE: &'static str = "subtitle";
    const SHORT: &'static str = "short";
    const EXPANDED: &'static str = "expanded";
    const COLLECTION: &'static str = "collection";
    const EDITION: &'static str = "edition";

    // **For now**, there is no public From<&str>/as_str method for TitleKind because
    // other ebook formats may have different (and potentially conflicting)
    // mappings (e.g., main-title, primary, etc.)
    pub(crate) fn from_str(kind: &str) -> Self {
        match kind {
            Self::MAIN => Self::Main,
            Self::SUBTITLE => Self::Subtitle,
            Self::SHORT => Self::Short,
            Self::COLLECTION => Self::Collection,
            Self::EDITION => Self::Edition,
            Self::EXPANDED => Self::Expanded,
            _ => Self::Unknown,
        }
    }

    /// Returns `true` if the title kind is [`TitleKind::Main`]
    pub fn is_main(&self) -> bool {
        matches!(self, Self::Main)
    }

    /// Returns `true` if the title kind is [`TitleKind::Subtitle`]
    pub fn is_subtitle(&self) -> bool {
        matches!(self, Self::Subtitle)
    }

    /// Returns `true` if the title kind is [`TitleKind::Short`]
    pub fn is_short(&self) -> bool {
        matches!(self, Self::Short)
    }

    /// Returns `true` if the title kind is [`TitleKind::Collection`]
    pub fn is_collection(&self) -> bool {
        matches!(self, Self::Collection)
    }

    /// Returns `true` if the title kind is [`TitleKind::Edition`]
    pub fn is_edition(&self) -> bool {
        matches!(self, Self::Edition)
    }

    /// Returns `true` if the title kind is [`TitleKind::Expanded`]
    pub fn is_expanded(&self) -> bool {
        matches!(self, Self::Expanded)
    }

    /// Returns `true` if the title kind is [`TitleKind::Unknown`]
    pub fn is_unknown(&self) -> bool {
        matches!(self, Self::Unknown)
    }
}

/// The version of an [`Ebook`](super::Ebook) format (e.g. `3.3`).
#[derive(Copy, Clone, Debug, Hash, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(
    /// Paradigm-shifting release.
    pub u16,
    /// Backwards-compatible, gradual update.
    pub u16,
);

impl Version {
    pub(crate) fn from_str(version: &str) -> Option<Self> {
        let mut components = version.trim().split('.').map(str::parse);

        Some(Self(
            // Required
            components.next()?.ok()?,
            // Optional
            components.next().unwrap_or(Ok(0)).ok()?,
        ))
    }

    /// Paradigm-shifting release number.
    pub fn major(&self) -> u16 {
        self.0
    }

    /// Backwards-compatible, gradual update number.
    pub fn minor(&self) -> u16 {
        self.1
    }
}

impl From<u16> for Version {
    fn from(version: u16) -> Self {
        Self(version, 0)
    }
}

impl Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}", self.0, self.1)
    }
}

#[cfg(test)]
mod tests {
    use crate::ebook::metadata::Version;

    #[test]
    fn test_version_from_str() {
        let expected = [
            ("2.0", Some(Version(2, 0))),
            ("3.1", Some(Version(3, 1))),
            ("3", Some(Version(3, 0))),
            (" 3.2 ", Some(Version(3, 2))),
            ("", None),
            ("x.y", None),
            ("2.3-", None),
        ];

        for (raw, expected_version) in expected {
            assert_eq!(expected_version, Version::from_str(raw));
        }
    }
}
