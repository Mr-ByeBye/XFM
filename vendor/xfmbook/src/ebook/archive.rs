// XFMBook, modified from rbook 0.7.13 by Devin Sterling (Apache-2.0).
pub(crate) mod errors;

use crate::ebook::archive::errors::{ArchiveError, ArchiveResult};
use crate::ebook::resource::{Resource, ResourceKey};
use crate::util;

use std::io::{self, Write};

pub(crate) trait Archive: util::sync::SendAndSync {
    fn contains_resource(&self, resource: &Resource) -> ArchiveResult<bool>;

    fn bytes(&self, resource: &Resource) -> ArchiveResult<Vec<u8>>;
    fn copy_resource(&self, resource: &Resource, writer: &mut dyn Write) -> ArchiveResult<u64> {
        let data = self.bytes(resource)?;
        writer
            .write_all(&data)
            .map_err(|source| ArchiveError::CannotRead {
                source,
                resource: resource.as_static(),
            })?;
        Ok(data.len() as u64)
    }

    fn read_resource_as_utf8_bytes(&self, resource: &Resource) -> ArchiveResult<Vec<u8>> {
        let bytes = self.bytes(resource)?;
        util::utf::into_utf8(bytes).map_err(|source| ArchiveError::InvalidUtf8Resource {
            resource: resource.as_static(),
            source,
        })
    }
}

#[derive(Copy, Clone)]
pub(crate) enum ResourceProvider<'ebook> {
    Archive(&'ebook dyn Archive),
}

impl ResourceProvider<'_> {
    pub(crate) fn copy_bytes<W: Write>(
        &self,
        resource: &Resource<'_>,
        mut writer: W,
    ) -> ArchiveResult<u64> {
        match self {
            Self::Archive(archive) => archive.copy_resource(resource, &mut writer),
        }
    }
}

////////////////////////////////////////////////////////////////////////////////
// HELPER FUNCTIONS

/// Helper method for archives that support resolving against paths.
pub(crate) fn extract_resource_path<'a>(resource: &'a Resource<'a>) -> ArchiveResult<&'a str> {
    match resource.key() {
        // Make the file "relative" otherwise retrieving the file will not work.
        // BookSource accepts package-relative paths.
        //
        // `/path/to/chapter%202.xhtml` -> `path/to/chapter 2.xhtml`
        ResourceKey::Value(value) => Ok(value.trim_start_matches('/')),
        ResourceKey::Position(_) => Err(ArchiveError::InvalidResource {
            source: io::Error::from(io::ErrorKind::InvalidFilename),
            resource: resource.as_static(),
        }),
    }
}

pub(crate) fn into_utf8_string(resource: &Resource, bytes: Vec<u8>) -> ArchiveResult<String> {
    util::utf::into_utf8_str(bytes).map_err(|source| ArchiveError::InvalidUtf8Resource {
        resource: resource.as_static(),
        source,
    })
}
