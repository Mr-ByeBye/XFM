// XFMBook, modified from rbook 0.7.13 by Devin Sterling (Apache-2.0).
//! Error-related types for an [`Epub`](super::Epub).

/// Possible format errors from an [`Epub`](super::Epub).
#[non_exhaustive]
#[derive(thiserror::Error, Debug)]
pub enum EpubError {
    ////////////////////////////////////////////////////////////////////////////////
    // General
    ////////////////////////////////////////////////////////////////////////////////
    /// Required EPUB structure is missing.
    #[error("Required attribute missing: {0}")]
    MissingAttribute(String),

    /// The value of a specified element is missing.
    #[error("Required text value is missing for element <{0}>")]
    MissingValue(String),

    /// An href pointing to a location is unencoded.
    #[error("Unencoded href (percent-encoding required): {0}")]
    UnencodedHref(String),

    ////////////////////////////////////////////////////////////////////////////////
    // Within `META-INF/container.xml`
    ////////////////////////////////////////////////////////////////////////////////
    /// Required EPUB structure is missing.
    #[error("Missing `rootfile` element referencing an `.opf` file in `META-INF/container.xml`")]
    NoOpfReference,

    ////////////////////////////////////////////////////////////////////////////////
    // Package-specific errors
    ////////////////////////////////////////////////////////////////////////////////
    /// Required EPUB structure is missing.
    #[error("Missing `package` element")]
    NoPackageFound,

    /// The EPUB `version` field on the `package` element is invalid.
    #[error("Invalid package epub `version`: {0}")]
    InvalidVersion(String),

    /// The `unique-identifier` field on the `package` element is invalid,
    /// referencing a non-existent `dc:identifier` entry by ID.
    #[error(
        "Invalid package `unique-identifier` referencing a non-existent `dc:identifier` entry by ID: {0}"
    )]
    InvalidUniqueIdentifier(String),

    /// The `prefix` field on the `package` element is malformed.
    #[error("Invalid package `prefix`: {0}")]
    InvalidPrefix(String),

    ////////////////////////////////////////////////////////////////////////////////
    // Metadata-specific errors
    ////////////////////////////////////////////////////////////////////////////////
    /// Required EPUB structure is missing.
    #[error("Missing `metadata` element")]
    NoMetadataFound,

    /// The `refines` field of a refinement is invalid,
    /// referencing a non-existent metadata entry.
    #[error("Invalid `refines` field referencing a non-existent id: {0}")]
    InvalidRefines(String),

    /// The `dc:title` metadata entry is missing.
    /// At least one is required.
    #[error("Missing `dc:title` metadata entry")]
    MissingTitle,

    /// The required `dc:language` metadata entry is missing.
    /// At least one is required.
    #[error("Missing `dc:language` metadata entry")]
    MissingLanguage,

    /// A cycle has been detected through a refinement `<meta>` chain.
    #[error("Cycle detected in metadata refinements; affected ID: {0}")]
    CyclicMeta(String),

    ////////////////////////////////////////////////////////////////////////////////
    // Manifest-specific errors
    ////////////////////////////////////////////////////////////////////////////////
    /// Required EPUB structure is missing.
    #[error("Missing `manifest` element")]
    NoManifestFound,

    /// An `item` element within the manifest contains a duplicate ID.
    #[error("Duplicate manifest `item` ID found: {0}")]
    DuplicateItemId(String),

    /// The manifest does not contain a reference pointing to a EPUB 3 ToC xhtml file.
    #[error("Manifest missing an `item` with the 'nav' property (Required for EPUB 3)")]
    NoXhtmlTocReference,

    ////////////////////////////////////////////////////////////////////////////////
    // Spine-specific errors
    ////////////////////////////////////////////////////////////////////////////////
    /// Required EPUB structure is missing.
    #[error("Missing `spine` element")]
    NoSpineFound,

    /// The `idref` field of a spine entry (`itemref`) points to
    /// a non-existent manifest entry (`item`).
    #[error(
        "Invalid spine entry `idref` field that references a non-existent manifest entry by ID: {0}"
    )]
    InvalidIdref(String),

    /// The `toc` field on the spine `spine` element points to
    /// a non-existent manifest entry (`item`).
    #[error("Invalid spine `toc` field that references a non-existent manifest entry by ID: {0}")]
    InvalidNcxReference(String),

    /// The `toc` field (referencing the NCX file by ID) on the `spine` is missing.
    #[error("Missing spine `toc` field (Required for EPUB 2)")]
    NoNcxReference,

    ////////////////////////////////////////////////////////////////////////////////
    // Within `toc.ncx/xhtml`
    ////////////////////////////////////////////////////////////////////////////////
    /// Required EPUB structure is missing.
    #[error("No navigation structure (nav or navMap) found in the ToC resource")]
    NoTocFound,
}
