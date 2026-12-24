// XFMBook, modified from rbook 0.7.13 by Devin Sterling (Apache-2.0).
//! Format-agnostic [`Spine`]-related content.

use crate::ebook::manifest::ManifestEntry;
use crate::ebook::resource::Resource;
use crate::util::Sealed;
use std::fmt::Display;

/// The "spine" of an [`Ebook`](super::Ebook) encompassing the canonical
/// reading order of textual resources intended for end-user reading.
pub trait Spine<'ebook>: Sealed {
    /// The [`PageDirection`] hint, indicating how readable content flows.
    fn page_direction(&self) -> PageDirection;

    /// The total number of [entries](SpineEntry) that makes up the spine.
    fn len(&self) -> usize;

    /// Returns the associated [`SpineEntry`] if the given `index` is less than
    /// [`Self::len`], otherwise [`None`].
    fn get(&self, index: usize) -> Option<impl SpineEntry<'ebook> + 'ebook>;

    /// Returns an iterator over all [entries](SpineEntry) within
    /// the spine in canonical order.
    fn iter(&self) -> impl Iterator<Item = impl SpineEntry<'ebook> + 'ebook> + 'ebook;

    /// Returns `true` if there are no [entries](SpineEntry).
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// An entry contained within a [`Spine`], encompassing associated metadata.
pub trait SpineEntry<'ebook>: Sealed {
    /// The canonical order of an entry (`0 = first entry`).
    fn order(&self) -> usize;

    /// The associated [`ManifestEntry`].
    fn manifest_entry(&self) -> Option<impl ManifestEntry<'ebook> + 'ebook>;

    /// The textual [`Resource`] intended for end-user reading an entry points to.
    fn resource(&self) -> Option<Resource<'ebook>> {
        self.manifest_entry().map(|entry| entry.resource())
    }
}

/// The default page direction preference for an [`ebook`](crate::Ebook).
#[non_exhaustive]
#[derive(Copy, Clone, Debug, Default, Hash, PartialEq, Eq)]
pub enum PageDirection {
    /// Pages flow from left-to-right (`ltr`).
    LeftToRight,
    /// Pages flow from right-to-left (`rtl`) (e.g., Manga).
    RightToLeft,
    /// No specified page direction preference (`default`).
    #[default]
    Default,
}

impl PageDirection {
    const DEFAULT: &'static str = "default";
    const LEFT_TO_RIGHT: &'static str = "ltr";
    const RIGHT_TO_LEFT: &'static str = "rtl";
    const LEFT_TO_RIGHT_BYTES: &'static [u8] = Self::LEFT_TO_RIGHT.as_bytes();
    const RIGHT_TO_LEFT_BYTES: &'static [u8] = Self::RIGHT_TO_LEFT.as_bytes();

    pub(crate) fn from_bytes(bytes: impl AsRef<[u8]>) -> Self {
        match bytes.as_ref() {
            Self::LEFT_TO_RIGHT_BYTES => Self::LeftToRight,
            Self::RIGHT_TO_LEFT_BYTES => Self::RightToLeft,
            _ => Self::Default,
        }
    }

    /// Returns `true` if the page direction is [`PageDirection::LeftToRight`].
    pub fn is_ltr(&self) -> bool {
        matches!(self, Self::LeftToRight)
    }

    /// Returns `true` if the page direction is [`PageDirection::RightToLeft`].
    pub fn is_rtl(&self) -> bool {
        matches!(self, Self::RightToLeft)
    }

    /// Returns `true` if the page direction is [`PageDirection::Default`].
    pub fn is_default(&self) -> bool {
        matches!(self, Self::Default)
    }

    /// Returns the string representation of a [`PageDirection`] preference.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::LeftToRight => Self::LEFT_TO_RIGHT,
            Self::RightToLeft => Self::RIGHT_TO_LEFT,
            Self::Default => Self::DEFAULT,
        }
    }
}

impl Display for PageDirection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::PageDirection;

    #[test]
    fn test_page_direction_from_bytes() {
        let expected = [
            (PageDirection::LeftToRight, "ltr"),
            (PageDirection::RightToLeft, "rtl"),
            (PageDirection::Default, ""),
            (PageDirection::Default, "auto"),
            (PageDirection::Default, "default"),
            // Must be `ltr`; not `left-to-right`/`LTR`
            (PageDirection::Default, "LTR"),
            (PageDirection::Default, "left-to-right"),
        ];

        for (expect, input) in expected {
            assert_eq!(expect, PageDirection::from_bytes(input));
        }
    }

    #[test]
    fn test_page_direction_display() {
        let expected = [
            ("ltr", PageDirection::LeftToRight),
            ("rtl", PageDirection::RightToLeft),
            ("default", PageDirection::Default),
        ];

        for (expect, input) in expected {
            assert_eq!(expect, input.to_string());
        }
    }
}
