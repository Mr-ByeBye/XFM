// XFMBook, modified from rbook 0.7.13 by Devin Sterling (Apache-2.0).
//! Format-agnostic table-of-contents; [`Toc`]-related content.

use crate::ebook::manifest::ManifestEntry;
use crate::ebook::resource::Resource;
use crate::ebook::toc::macros::toc_entry_kind;
use crate::util::Sealed;
use std::fmt::Display;

/// The Table of Contents (ToC), aiding navigation throughout an ebook [`Ebook`](super::Ebook).
pub trait Toc<'ebook>: Sealed {
    /// Returns the **root** [`TocEntry`] of the primary TOC, or [`None`] if it does not exist.
    fn contents(&self) -> Option<impl TocEntry<'ebook> + 'ebook>;

    /// Returns the **root** [`TocEntry`] for the given [`TocEntryKind`],
    /// or [`None`] if it does not exist.
    fn by_kind(
        &self,
        kind: impl Into<TocEntryKind<'ebook>>,
    ) -> Option<impl TocEntry<'ebook> + 'ebook>;

    /// Returns an iterator over all **root** [entries](TocEntry).
    fn iter(&self) -> impl Iterator<Item = impl TocEntry<'ebook>> + 'ebook;
}

/// An entry contained within a [`Toc`], encompassing associated metadata.
pub trait TocEntry<'ebook>: Sealed {
    /// The depth of an entry relative to the root ([`0 = root`](Self::is_root)).
    fn depth(&self) -> usize;

    /// The human-readable label.
    fn label(&self) -> &'ebook str;

    /// The semantic kind of content associated with an entry.
    fn kind(&self) -> TocEntryKind<'ebook>;

    /// The associated [`ManifestEntry`].
    fn manifest_entry(&self) -> Option<impl ManifestEntry<'ebook> + 'ebook>;

    /// The [`Resource`] intended to navigate to from an entry.
    fn resource(&self) -> Option<Resource<'ebook>> {
        self.manifest_entry().map(|entry| entry.resource())
    }

    /// Returns the associated direct child [`TocEntry`] if the given `index` is less than
    /// [`Self::len`], otherwise [`None`].
    fn get(&self, index: usize) -> Option<impl TocEntry<'ebook> + 'ebook>;

    /// Returns an iterator over direct child entries
    /// (whose [`depth`](TocEntry::depth) is one greater than the parent).
    fn iter(&self) -> impl Iterator<Item = impl TocEntry<'ebook> + 'ebook> + 'ebook;

    /// Returns a recursive iterator over **all** children.
    fn flatten(&self) -> impl Iterator<Item = impl TocEntry<'ebook> + 'ebook> + 'ebook;

    /// The total number of direct [`children`](Self::iter) a toc entry has.
    fn len(&self) -> usize;

    /// Returns `true` if there are no children.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Returns `true` if the depth of a toc entry is `0`, indicating the root.
    fn is_root(&self) -> bool {
        self.depth() == 0
    }

    /// Calculates and returns the **maximum** depth relative to an entry.
    /// In other words, how many levels deep is the most-nested child?
    fn max_depth(&self) -> usize {
        self.iter()
            .fold(0, |depth, child| depth.max(1 + child.max_depth()))
    }

    /// Calculates and returns the **total** number of all (direct and nested)
    /// children relative to an entry.
    fn total_len(&self) -> usize {
        self.iter()
            .fold(0, |total, child| total + child.total_len() + 1)
    }
}

toc_entry_kind! {
    Acknowledgments => "acknowledgments",
    Afterword => "afterword",
    Appendix => "appendix",
    BackMatter => "backmatter",
    Bibliography => "bibliography",
    // https://idpf.org/epub/20/spec/OPF_2.0_final_spec.html#Section2.6
    // specifies "text" as **First "real" page of content (e.g. "Chapter 1")**.
    BodyMatter => "bodymatter" | "text",
    Chapter => "chapter",
    Colophon => "colophon",
    Conclusion => "conclusion",
    Contributors => "contributors",
    CopyrightPage => "copyright-page" | "copyright",
    Cover => "cover",
    Dedication => "dedication",
    Endnotes => "endnotes",
    Epigraph => "epigraph",
    Epilogue => "epilogue",
    Errata => "errata",
    Footnotes => "footnotes",
    Foreword => "foreword",
    FrontMatter => "frontmatter",
    Glossary => "glossary",
    Imprint => "imprint",
    Index => "index",
    Introduction => "introduction",
    Landmarks => "landmarks",
    ListOfIllustrations => "loi",
    ListOfAudio => "loa",
    ListOfTables => "lot",
    ListOfVideos => "lov",
    PageList => "page-list",
    Part => "part",
    Preamble => "preamble",
    Preface => "preface",
    Prologue => "prologue",
    Qna => "qna",
    TitlePage => "titlepage" | "title-page",
    Toc => "toc",
    Volume => "volume",
}

mod macros {
    macro_rules! toc_entry_kind {
        {
            $($map_enum:ident => $map_string:literal $(| $additional_mapping:literal)*,)*
        } => {
            /// The kinds of content that may be associated with table of content
            /// [entries](TocEntry).
            #[non_exhaustive]
            #[derive(Copy, Clone, Debug, Default, Hash, PartialEq, Eq)]
            pub enum TocEntryKind<'ebook> {
                $(
                #[doc = concat!("Maps to `", $map_string, "`.")]
                $(
                #[doc = concat!("- `", $additional_mapping, "` → `", $map_string, "`")]
                )*
                ///
                #[doc = concat!("<https://www.w3.org/TR/epub-ssv-11/#", $map_string, ">.")]
                #[doc = concat!(
                    " # use rbook::ebook::toc::TocEntryKind::{self, ",
                    stringify!($map_enum),
                    "};"
                )]
                #[doc = concat!(
                    "assert_eq!(TocEntryKind::",
                    stringify!($map_enum),
                    ", TocEntryKind::from(\"",
                    $map_string,
                    "\"))"
                )]
                $map_enum,
                )*
                /// An unknown entry kind.
                #[default]
                Unknown,
                /// An entry kind not mapped to any other variants.
                Other(&'ebook str),
            }

            impl TocEntryKind<'_> {
                /// Returns the string form of a [`TocEntryKind`].
                pub fn as_str(&self) -> &str {
                    match self {
                        $(Self::$map_enum => $map_string,)*
                        Self::Unknown => "unknown",
                        Self::Other(value) => value,
                    }
                }
            }

            impl<'ebook, S: AsRef<str> + ?Sized> From<&'ebook S> for TocEntryKind<'ebook> {
                fn from(value: &'ebook S) -> Self {
                    let value = value.as_ref();

                    match value {
                        $($map_string $(| $additional_mapping)* => Self::$map_enum,)*
                        "" => Self::Unknown,
                        _ => Self::Other(value)
                    }
                }
            }

            impl<'ebook> From<&'ebook Self> for TocEntryKind<'ebook> {
                fn from(value: &'ebook Self) -> Self {
                    match value {
                        $(Self::$map_enum => Self::$map_enum,)*
                        Self::Unknown => Self::Unknown,
                        Self::Other(other) => Self::Other(other)
                    }
                }
            }

            impl Display for TocEntryKind<'_> {
                fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                    f.write_str(self.as_str())
                }
            }
        };
    }

    pub(super) use toc_entry_kind;
}
