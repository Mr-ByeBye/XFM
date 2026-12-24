// XFMBook, modified from rbook 0.7.13 by Devin Sterling (Apache-2.0).
// Shared general constants //
// Elements
const _HEAD: &str = "head";
const _META: &str = "meta";
const _LINK: &str = "link";
// Attribute keys
const _VERSION: &str = "version";
const _NAME: &str = "name";
const _CONTENT: &str = "content";
const _MEDIA_TYPE: &str = "media-type";
const _HREF: &str = "href";
const _REL: &str = "rel";
// General
const _TITLE: &str = "title";

pub(crate) mod xml {

    pub(crate) const ID: &str = "id";
    pub(crate) const LANG: &str = "xml:lang";
}

pub(crate) mod epub {

    // Attribute keys
    pub(crate) const TYPE: &str = "epub:type";
}

// Currently, this module is only used when the `write` feature is enabled.

pub(crate) mod dc {

    // Elements
    pub(crate) const PREFIX: &str = "dc";
    pub(crate) const TITLE: &str = "dc:title";
    pub(crate) const LANGUAGE: &str = "dc:language";
    pub(crate) const IDENTIFIER: &str = "dc:identifier";
    pub(crate) const CREATOR: &str = "dc:creator";
    pub(crate) const CONTRIBUTOR: &str = "dc:contributor";
    pub(crate) const DATE: &str = "dc:date";
    pub(crate) const DESCRIPTION: &str = "dc:description";
    pub(crate) const PUBLISHER: &str = "dc:publisher";
    pub(crate) const SUBJECT: &str = "dc:subject";
    pub(crate) const MODIFIED: &str = "dcterms:modified";
    pub(crate) const RIGHTS: &str = "dc:rights";
}

pub(crate) mod ocf {

    // Paths
    pub(crate) const CONTAINER_PATH: &str = "META-INF/container.xml";

    // Elements
    pub(crate) const ROOT_FILE: &str = "rootfile";

    // Rootfile attribute keys
    pub(crate) const FULL_PATH: &str = "full-path";
    pub(crate) const MEDIA_TYPE: &str = super::_MEDIA_TYPE;
}

pub(crate) mod opf {

    // Elements
    pub(crate) const PACKAGE: &str = "package";
    pub(crate) const METADATA: &str = "metadata";
    pub(crate) const META: &str = super::_META;
    pub(crate) const LINK: &str = super::_LINK;
    pub(crate) const MANIFEST: &str = "manifest";
    pub(crate) const SPINE: &str = "spine";
    pub(crate) const GUIDE: &str = "guide";
    pub(crate) const ITEM: &str = "item";
    pub(crate) const ITEMREF: &str = "itemref";
    pub(crate) const REFERENCE: &str = "reference";

    // Package attribute keys
    pub(crate) const VERSION: &str = super::_VERSION;
    pub(crate) const UNIQUE_ID: &str = "unique-identifier";
    pub(crate) const PREFIX: &str = "prefix";

    // Legacy EPUB 2 metadata attribute keys
    pub(crate) const NAME: &str = super::_NAME;
    pub(crate) const CONTENT: &str = super::_CONTENT;

    // Metadata attribute keys
    pub(crate) const PROPERTY: &str = "property";
    pub(crate) const REFINES: &str = "refines";
    pub(crate) const TEXT_DIR: &str = "dir";

    // Link attribute keys
    pub(crate) const REL: &str = super::_REL; // link only
    pub(crate) const HREFLANG: &str = "hreflang";

    // Metadata refinements
    pub(crate) const TITLE_TYPE: &str = "title-type";
    pub(crate) const IDENTIFIER_TYPE: &str = "identifier-type";
    pub(crate) const FILE_AS: &str = "file-as";
    pub(crate) const ROLE: &str = "role";
    pub(crate) const AUTHORITY: &str = "authority";
    pub(crate) const TERM: &str = "term";
    pub(crate) const ALTERNATE_SCRIPT: &str = "alternate-script";
    pub(crate) const DISPLAY_SEQ: &str = "display-seq";
    pub(crate) const SCHEME: &str = "scheme";

    // Metadata attribute values
    /// Legacy EPUB 2 cover image reference.
    pub(crate) const COVER: &str = "cover";
    pub(crate) const GENERATOR: &str = "generator";
    /// Value of [`OPF_EVENT`] attribute.
    pub(crate) const MODIFICATION: &str = "modification";
    /// Value of [`OPF_EVENT`] attribute.
    pub(crate) const PUBLICATION: &str = "publication";
    /// Value of [`TITLE_TYPE`] refinement.
    pub(crate) const MAIN_TITLE_TYPE: &str = "main";

    // Manifest item properties
    pub(crate) const COVER_IMAGE: &str = "cover-image";
    pub(crate) const NAV_PROPERTY: &str = "nav";

    // Manifest attribute keys
    pub(crate) const FALLBACK: &str = "fallback";
    pub(crate) const MEDIA_OVERLAY: &str = "media-overlay";

    // Spine attribute keys
    pub(crate) const TOC: &str = "toc";
    pub(crate) const PAGE_DIRECTION: &str = "page-progression-direction";
    pub(crate) const IDREF: &str = "idref";
    pub(crate) const LINEAR: &str = "linear";

    // Spine attribute values
    pub(crate) const YES: &str = "yes";

    // Guide attribute keys
    pub(crate) const TITLE: &str = super::_TITLE;
    pub(crate) const TYPE: &str = "type";

    // Attribute keys
    pub(crate) const MEDIA_TYPE: &str = super::_MEDIA_TYPE;
    pub(crate) const PROPERTIES: &str = "properties";
    pub(crate) const HREF: &str = super::_HREF;

    // Legacy Meta attribute keys
    pub(crate) const OPF_ROLE: &str = "opf:role";
    pub(crate) const OPF_FILE_AS: &str = "opf:file-as";
    pub(crate) const OPF_SCHEME: &str = "opf:scheme";
    pub(crate) const OPF_AUTHORITY: &str = "opf:authority";
    pub(crate) const OPF_TERM: &str = "opf:term";
    pub(crate) const OPF_ALT_REP: &str = "opf:alt-rep";
    pub(crate) const OPF_ALT_REP_LANG: &str = "opf:alt-rep-lang";
    pub(crate) const OPF_EVENT: &str = "opf:event";
}

pub(crate) mod xhtml {

    // Elements
    pub(crate) const ANCHOR: &str = "a";
    pub(crate) const LIST_ITEM: &str = "li";
    pub(crate) const NAV: &str = "nav";
    pub(crate) const ORDERED_LIST: &str = "ol";

    // Attribute keys
    pub(crate) const HREF: &str = super::_HREF;
}

pub(crate) mod ncx {

    // Elements
    pub(crate) const DOC_TITLE: &str = "docTitle";
    pub(crate) const NAV_MAP: &str = "navMap";
    pub(crate) const PAGE_LIST: &str = "pageList";
    pub(crate) const NAV_POINT: &str = "navPoint";
    pub(crate) const PAGE_TARGET: &str = "pageTarget";
    pub(crate) const NAV_LABEL: &str = "navLabel";
    pub(crate) const CONTENT: &str = super::_CONTENT;

    // pageList attribute keys
    pub(crate) const TYPE: &str = "type";
    pub(crate) const SRC: &str = "src";
}
