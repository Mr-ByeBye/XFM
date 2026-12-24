// XFMBook, modified from rbook 0.7.13 by Devin Sterling (Apache-2.0).
use crate::ebook::archive::Archive;
use crate::ebook::errors::ArchiveResult;
use crate::ebook::resource::{Resource, ResourceKey};
use crate::util::uri;
use std::io::Write;

pub(super) struct EpubArchive(Box<dyn Archive>);

impl EpubArchive {
    // The archive is either:
    // - ZipArchive (zipped/packaged EPUB)
    // - DirArchive (unzipped/exploded EPUB)
    // - EmptyArchive (EPUB created in-memory)
    pub(super) fn new(base: Box<dyn Archive>) -> Self {
        Self(base)
    }

    /// Avoids double-decoding the given `resource` key, as it is already percent-decoded.
    pub(super) fn contains_resource_decoded(&self, resource: &Resource) -> ArchiveResult<bool> {
        self.0.contains_resource(resource)
    }

    /// Similar to [`Self::contains_resource_decoded`], avoids double-decoding the key.
    pub(super) fn copy_resource_decoded(
        &self,
        resource: &Resource,
        writer: &mut dyn Write,
    ) -> ArchiveResult<u64> {
        // Since the given resource key is already decoded,
        // calling `transform_href` is not needed.
        self.0.copy_resource(resource, writer)
    }

    fn transform_resource<'a>(resource: &'a Resource<'_>) -> Resource<'a> {
        Resource::from(match resource.key() {
            // Ensure the given resource key value is decoded
            ResourceKey::Value(href) => Self::transform_href(href),
            ResourceKey::Position(position) => ResourceKey::Position(*position),
        })
    }

    fn transform_href(href: &str) -> ResourceKey<'_> {
        // If `is_encoded` is `true`, the given href is not decoded.
        // - This avoids double-decoding
        //
        // Unlike `transform_owned_href`, this method does not add a `/` prefix.
        // Adding a prefix is not required as paths given to this method are already
        // prefixed with `/`.
        ResourceKey::Value(uri::decode(href))
    }
}

impl std::fmt::Debug for EpubArchive {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("EpubArchive")
    }
}
impl Archive for EpubArchive {
    fn bytes(&self, resource: &Resource) -> ArchiveResult<Vec<u8>> {
        self.0.bytes(&Self::transform_resource(resource))
    }
    fn contains_resource(&self, resource: &Resource) -> ArchiveResult<bool> {
        self.0
            .contains_resource(&Self::transform_resource(resource))
    }

    fn copy_resource(&self, resource: &Resource, writer: &mut dyn Write) -> ArchiveResult<u64> {
        self.0
            .copy_resource(&Self::transform_resource(resource), writer)
    }
}
