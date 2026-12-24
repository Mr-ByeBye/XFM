// XFMBook, modified from rbook 0.7.13 by Devin Sterling (Apache-2.0).
//! Format-agnostic [`Resource`] types for ebooks.

pub(crate) mod consts;

use crate::ebook::element::Href;
use crate::util::str::{StrExt, StringExt};
use std::borrow::Cow;
use std::fmt::{Debug, Display};
use std::path::Path;

/// A resource within an [`Ebook`](crate::Ebook), pointing to where associated content is stored.
#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub struct Resource<'a> {
    key: ResourceKey<'a>,
    kind: ResourceKind<'a>,
}

impl<'a> Resource<'a> {
    pub(crate) fn new(kind: impl Into<ResourceKind<'a>>, key: impl Into<ResourceKey<'a>>) -> Self {
        Self {
            kind: kind.into(),
            key: key.into(),
        }
    }

    pub(crate) fn as_static(&self) -> Resource<'static> {
        Resource {
            key: self.key.as_static(),
            kind: self.kind.as_static(),
        }
    }

    /// The [`ResourceKey`], indicating where the associated content is held.
    pub fn key(&self) -> &ResourceKey<'a> {
        &self.key
    }

    /// The [`ResourceKind`], indicating if a resource is an `XHTML` file,
    /// `JPEG` image, `CSS` stylesheet, etc.
    pub fn kind(&self) -> &ResourceKind<'a> {
        &self.kind
    }
}

impl Display for Resource<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}@{:?}", self.kind, self.key)
    }
}

impl<'a, Kind: Into<ResourceKind<'a>>, Key: Into<ResourceKey<'a>>> From<(Kind, Key)>
    for Resource<'a>
{
    fn from((kind, key): (Kind, Key)) -> Self {
        Self::new(kind, key)
    }
}

impl<'a, K: Into<ResourceKey<'a>>> From<K> for Resource<'a> {
    fn from(value: K) -> Self {
        Self::new(ResourceKind::UNSPECIFIED, value)
    }
}

impl<'a> From<&'a Self> for Resource<'a> {
    fn from(value: &'a Self) -> Self {
        Self::new(&value.kind, &value.key)
    }
}

/// A key identifying where the content is held for a [`Resource`], either by
/// [`string`](ResourceKey::Value) or numeric [`position`](ResourceKey::Position).
#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub enum ResourceKey<'a> {
    /// A string-based [`key`](ResourceKey) (e.g., `file path`, `URI`)
    /// that references where a [`resource`](Resource) is stored.
    Value(Cow<'a, str>),

    /// A numeric index-based [`key`](ResourceKey) for locations that
    /// cannot be represented with a string value.
    Position(usize),
}

impl ResourceKey<'_> {
    fn as_static(&self) -> ResourceKey<'static> {
        match self {
            Self::Value(value) => ResourceKey::Value(Cow::Owned(value.to_string())),
            Self::Position(position) => ResourceKey::Position(*position),
        }
    }

    /// Returns the contained value if `self` is [`ResourceKey::Value`].
    pub fn value(&self) -> Option<&str> {
        match self {
            Self::Value(value) => Some(value),
            Self::Position(_) => None,
        }
    }

    /// Returns the contained position if `self` is [`ResourceKey::Position`].
    pub fn position(&self) -> Option<usize> {
        match self {
            Self::Position(position) => Some(*position),
            Self::Value(_) => None,
        }
    }
}

/// It is expected that the given `path` is UTF-8 compliant.
/// Otherwise, the associated resource will never be found within an ebook.
impl<'a> From<&'a Path> for ResourceKey<'a> {
    fn from(path: &'a Path) -> Self {
        let mut value = path.to_string_lossy();

        if cfg!(windows) && value.contains('\\') {
            value = Cow::Owned(value.replace('\\', "/"));
        }

        Self::Value(value)
    }
}

impl<'a> From<Href<'a>> for ResourceKey<'a> {
    fn from(value: Href<'a>) -> Self {
        Self::Value(Cow::Borrowed(value.path().as_str()))
    }
}

impl<'a> From<&'a str> for ResourceKey<'a> {
    fn from(value: &'a str) -> Self {
        Self::Value(Cow::Borrowed(value))
    }
}

impl<'a> From<&'a String> for ResourceKey<'a> {
    fn from(value: &'a String) -> Self {
        Self::Value(Cow::Borrowed(value))
    }
}

impl From<String> for ResourceKey<'_> {
    fn from(value: String) -> Self {
        Self::Value(Cow::Owned(value))
    }
}

impl<'a> From<Cow<'a, str>> for ResourceKey<'a> {
    fn from(value: Cow<'a, str>) -> Self {
        Self::Value(value)
    }
}

impl From<usize> for ResourceKey<'_> {
    fn from(value: usize) -> Self {
        Self::Position(value)
    }
}

impl<'a> From<&'a Self> for ResourceKey<'a> {
    fn from(value: &'a Self) -> Self {
        match value {
            Self::Value(value) => Self::Value(Cow::Borrowed(value)),
            Self::Position(position) => Self::Position(*position),
        }
    }
}

/// The kind of [`resource`](Resource) contained within an ebook based on
/// [`MIME`](https://developer.mozilla.org/en-US/docs/Web/HTTP/Guides/MIME_types),
/// useful for inferring if a resource is an `XHTML` file, `PNG` image, etc.
#[derive(Clone, Debug, Hash, Eq)]
pub struct ResourceKind<'a>(Cow<'a, str>);

impl ResourceKind<'_> {
    const _UNSPECIFIED: &'static str = "";
    const _APPLICATION: &'static str = "application";
    const _AUDIO: &'static str = "audio";
    const _FONT: &'static str = "font";
    const _IMAGE: &'static str = "image";
    const _TEXT: &'static str = "text";
    const _VIDEO: &'static str = "video";

    /// An unspecified or unknown resource.
    pub const UNSPECIFIED: ResourceKind<'static> = Self::borrowed(Self::_UNSPECIFIED);

    /// Resources that require an application to use, such as `XHTML` files.
    pub const APPLICATION: ResourceKind<'static> = Self::borrowed(Self::_APPLICATION);

    /// Audio or music resources, such as `AAC` and `MP3`.
    pub const AUDIO: ResourceKind<'static> = Self::borrowed(Self::_AUDIO);

    /// Font-related resources, such as `OTF` and `WOFF`.
    pub const FONT: ResourceKind<'static> = Self::borrowed(Self::_FONT);

    /// Image-related resources, such as `JPEG` and `PNG`.
    pub const IMAGE: ResourceKind<'static> = Self::borrowed(Self::_IMAGE);

    /// Text-only human-readable resources, such as `TXT` and `CSS`.
    pub const TEXT: ResourceKind<'static> = Self::borrowed(Self::_TEXT);

    /// Video-related resources, such as `OPUS` and `AV1`.
    pub const VIDEO: ResourceKind<'static> = Self::borrowed(Self::_VIDEO);

    const fn borrowed(static_str: &str) -> ResourceKind<'_> {
        ResourceKind(Cow::Borrowed(static_str))
    }

    fn as_static(&self) -> ResourceKind<'static> {
        ResourceKind(Cow::Owned(self.0.to_string()))
    }

    /// The raw underlying string of a resource kind.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The maintype of a resource kind.
    /// For an ebook, the maintype is generally one of the following:
    /// - `application`
    /// - `audio`
    /// - `font`
    /// - `image`
    /// - `text`
    /// - `video`
    pub fn maintype(&self) -> &str {
        self.0.split('/').next().unwrap_or_default()
    }

    /// The subtype, immediately after the [`maintype`](Self::maintype)
    /// separated by a forward slash (`/`).
    pub fn subtype(&self) -> &str {
        self.0.split(['/', '+', ';']).nth(1).unwrap_or_default()
    }

    /// The suffix, after the [`subtype`](Self::subtype) separated by a plus symbol (`+`).
    /// Depending on the type, a suffix may not be applicable:
    /// - Present: `application/xhtml+xml`
    /// - Not Present: `application/xml`
    pub fn suffix(&self) -> Option<&str> {
        // Remove parameters as it can conflict with finding the suffix
        let base_type = self.0.split(';').next()?;
        // With the parameters removed, find the suffix
        base_type.rfind('+').map(|index| &base_type[index + 1..])
    }

    /// The raw parameters string of a resource kind.
    pub fn params(&self) -> Option<&str> {
        self.0.find(';').map(|index| self.0[index + 1..].trim())
    }

    /// Returns an iterator over all the parameters contained within a resource kind.
    /// Each `Item` within the iterator is a tuple containing the `key` and `value`
    /// of a parameter.
    pub fn params_iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.params()
            .unwrap_or_default()
            .split(';')
            .filter_map(|param| param.split_once('='))
            .map(|(key, value)| (key.trim(), value.trim()))
    }

    /// Returns the parameter value associated with the given key if present, otherwise [None].
    pub fn by_param(&self, param_key: &str) -> Option<&str> {
        self.params_iter()
            .find_map(|(key, value)| (param_key == key).then_some(value))
    }

    /// Returns `true` if the maintype or subtype is **not** present.
    pub fn is_unspecified(&self) -> bool {
        self.subtype().is_empty() || self.maintype().is_empty()
    }

    /// Returns `true` if the kind of resource is an application-level resource.
    pub fn is_application(&self) -> bool {
        self.maintype().eq_ignore_ascii_case(Self::_APPLICATION)
    }

    /// Returns `true` if the kind of resource is audio.
    pub fn is_audio(&self) -> bool {
        self.maintype().eq_ignore_ascii_case(Self::_AUDIO)
    }

    /// Returns `true` if the kind of resource is a font.
    pub fn is_font(&self) -> bool {
        if self.maintype().eq_ignore_ascii_case(Self::_FONT) {
            return true;
        }

        let subtype = self.subtype();
        // Legacy/obsolete MIME handling
        subtype.starts_with_ignore_case("font-")
            || subtype.starts_with_ignore_case("x-font")
            // Special cases regarding EPUB core media
            || subtype.eq_ignore_ascii_case("vnd.ms-fontobject")
            || subtype.eq_ignore_ascii_case("vnd.ms-opentype")
    }

    /// Returns `true` if the kind of resource is an image.
    pub fn is_image(&self) -> bool {
        self.maintype().eq_ignore_ascii_case(Self::_IMAGE)
    }

    /// Returns `true` if the kind of resource is text-related.
    pub fn is_text(&self) -> bool {
        self.maintype().eq_ignore_ascii_case(Self::_TEXT)
    }

    /// Returns `true` if the kind of resource is a video.
    pub fn is_video(&self) -> bool {
        self.maintype().eq_ignore_ascii_case(Self::_VIDEO)
    }
}

impl PartialEq for ResourceKind<'_> {
    fn eq(&self, other: &Self) -> bool {
        fn extract_type<'a>(kind: &'a ResourceKind) -> (&'a str, bool) {
            let mut split = kind.0.split(';');
            let full_type = split
                .next()
                .expect("`split` guarantees at least one entry")
                .trim();
            let has_params = split.next().is_some();
            (full_type, has_params)
        }

        let (self_type, self_has_params) = extract_type(self);
        let (other_type, other_has_params) = extract_type(other);

        // - Params must match
        // - Types must match (main, sub, and suffix)
        if self_has_params != other_has_params || !self_type.eq_ignore_ascii_case(other_type) {
            return false;
        }
        // If neither has parameters as this point, they're identical.
        if !self_has_params && !other_has_params {
            return true;
        }

        // Compare parameters
        let mut self_params = self.params_iter().collect::<Vec<_>>();
        let mut other_params = other.params_iter().collect::<Vec<_>>();

        if self_params.len() != other_params.len() {
            return false;
        }

        // Sort from [A-z] to ensure proper order (KEY_A == key_a)
        self_params.sort_unstable_by_key(|(k, _)| k.to_ascii_lowercase());
        other_params.sort_unstable_by_key(|(k, _)| k.to_ascii_lowercase());

        // Compare key (case-insensitive) and value (case-sensitive)
        self_params
            .iter()
            .zip(other_params)
            .all(|(&(k1, v1), (k2, v2))| k1.eq_ignore_ascii_case(k2) && v1.eq(v2))
    }
}

impl Display for ResourceKind<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl AsRef<str> for ResourceKind<'_> {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl<'a> From<&'a str> for ResourceKind<'a> {
    fn from(value: &'a str) -> Self {
        Self(value.trim().into())
    }
}

impl From<String> for ResourceKind<'_> {
    fn from(mut value: String) -> Self {
        value.trim_in_place();
        Self(value.into())
    }
}

impl<'a> From<Cow<'a, str>> for ResourceKind<'a> {
    fn from(value: Cow<'a, str>) -> Self {
        match value {
            Cow::Borrowed(borrowed) => Self::from(borrowed),
            Cow::Owned(owned) => Self::from(owned),
        }
    }
}

impl<'a> From<&'a Self> for ResourceKind<'a> {
    fn from(value: &'a Self) -> Self {
        Self(Cow::Borrowed(&*value.0))
    }
}
