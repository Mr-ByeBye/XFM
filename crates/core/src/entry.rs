use std::{
    ffi::{OsStr, OsString},
    path::PathBuf,
    sync::Arc,
    time::SystemTime,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Directory,
    Application,
    File,
    Other,
    Unknown,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Attributes {
    pub readonly: bool,
    pub hidden: bool,
    pub system: bool,
    pub archive: bool,
    pub directory: bool,
    pub link: bool,
    pub compressed: bool,
    pub encrypted: bool,
    pub offline: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EntryDetails {
    pub created: Option<SystemTime>,
    pub accessed: Option<SystemTime>,
    attributes: Option<u16>,
}

impl EntryDetails {
    pub fn new(
        created: Option<SystemTime>,
        accessed: Option<SystemTime>,
        attributes: Attributes,
    ) -> Self {
        Self {
            created,
            accessed,
            attributes: Some(attributes.bits()),
        }
    }

    pub fn attributes(&self) -> Option<Attributes> {
        self.attributes.map(Attributes::from_bits)
    }

    pub fn set_attributes(&mut self, value: Option<Attributes>) {
        self.attributes = value.map(Attributes::bits);
    }
}

// 只压缩常驻的目录元数据, 属性比较仍使用展开后的原字段顺序
impl Attributes {
    fn bits(self) -> u16 {
        u16::from(self.readonly)
            | (u16::from(self.hidden) << 1)
            | (u16::from(self.system) << 2)
            | (u16::from(self.archive) << 3)
            | (u16::from(self.directory) << 4)
            | (u16::from(self.link) << 5)
            | (u16::from(self.compressed) << 6)
            | (u16::from(self.encrypted) << 7)
            | (u16::from(self.offline) << 8)
    }

    fn from_bits(flags: u16) -> Self {
        Self {
            readonly: flags & 1 != 0,
            hidden: flags & (1 << 1) != 0,
            system: flags & (1 << 2) != 0,
            archive: flags & (1 << 3) != 0,
            directory: flags & (1 << 4) != 0,
            link: flags & (1 << 5) != 0,
            compressed: flags & (1 << 6) != 0,
            encrypted: flags & (1 << 7) != 0,
            offline: flags & (1 << 8) != 0,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub details: EntryDetails,
    pub path: PathBuf,
    pub label: EntryLabel,
    pub kind: Kind,
    pub symlink: bool,
    pub hidden: bool,
    pub size: Option<u64>,
    pub modified: Option<SystemTime>,
}

// 本地条目借用路径, 设备对象和显式别名才需要独立存储
#[derive(Clone, Debug, Default)]
pub struct EntryLabel(Option<Box<(OsString, Option<OsString>)>>);

impl EntryLabel {
    pub fn custom(name: OsString, extension: Option<OsString>) -> Self {
        Self(Some(Box::new((name, extension))))
    }
}

impl Entry {
    #[inline]
    pub fn name(&self) -> &OsStr {
        match self.label.0.as_deref() {
            None => self.path.file_name().unwrap_or(self.path.as_os_str()),
            Some((name, _)) => name,
        }
    }

    #[inline]
    pub fn extension(&self) -> Option<&OsStr> {
        match self.label.0.as_deref() {
            None => self.path.extension(),
            Some((_, ext)) => ext.as_deref(),
        }
    }
}

// iWork 也会把文档存成目录包, 列表中的目录不一定有单独的扩展名字段.
pub fn is_iwork_package(entry: &Entry) -> bool {
    entry.kind == Kind::Directory && has_iwork_extension(&entry.path)
}

pub fn has_iwork_extension(path: &std::path::Path) -> bool {
    path.extension().is_some_and(|ext| {
        ["pages", "numbers", "key"]
            .iter()
            .any(|name| ext.eq_ignore_ascii_case(std::ffi::OsStr::new(name)))
    })
}

#[derive(Clone, Debug, Default)]
pub struct Directory {
    pub entries: Arc<[Entry]>,
    pub skipped: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attribute_combinations_and_missing_metadata_remain_distinct() {
        assert_eq!(EntryDetails::default().attributes(), None);
        for bits in 0..512 {
            let flags = Attributes::from_bits(bits);
            assert_eq!(flags.bits(), bits);
            let details = EntryDetails::new(None, None, flags);
            assert_eq!(details.attributes(), Some(flags));
        }
    }

    #[test]
    fn local_names_follow_the_path_and_explicit_labels_stay_independent() {
        let mut file = Entry {
            path: "parent.with.dot/.hidden".into(),
            label: EntryLabel::default(),
            details: EntryDetails::default(),
            kind: Kind::File,
            symlink: false,
            hidden: true,
            size: None,
            modified: None,
        };
        assert_eq!(file.name(), ".hidden");
        assert_eq!(file.extension(), None);
        file.path.set_file_name("资料.备份.zip");
        assert_eq!(file.name(), "资料.备份.zip");
        assert_eq!(file.extension(), Some(OsStr::new("zip")));
        file.label = EntryLabel::custom("report.pages".into(), None);
        assert_eq!(file.name(), "report.pages");
        assert_eq!(file.extension(), None);
        file.label = EntryLabel::custom("photo.jpg".into(), Some("jpg".into()));
        file.path = "device-id".into();
        assert_eq!(file.name(), "photo.jpg");
        assert_eq!(file.extension(), Some(OsStr::new("jpg")));
    }
}
