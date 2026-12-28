use super::*;
use crate::{Entry, Kind, SortKey};
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ViewScope {
    #[default]
    Here,
    Tree,
    Category(usize),
    Global,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct FolderOptions {
    pub align: Vec<(SortKey, u8)>,
    pub include: String,
    pub exclude: String,
    pub include_dirs: String,
    // 旧配置的隐藏规则同时作用于文件和文件夹
    pub exclude_dirs: Option<String>,
    pub regex: [bool; 4],
    pub attributes: [u16; 4],
    pub manual: Vec<String>,
    pub tag_column: Option<bool>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderRule {
    pub view: DirectoryView,
    pub options: FolderOptions,
    pub scope: ViewScope,
    pub label: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FolderViews {
    pub rules: Vec<FolderRule>,
    pub templates: Vec<FolderRule>,
    // 右键列头组合独立于各目录实际显示的列, 按名称引用避免删除后切换到其他组合
    pub header_sets: Vec<(String, Vec<DetailColumn>)>,
    pub header_set: Option<String>,
    // 旧内置预设曾写入关闭标签列, 完成一次兼容后保留用户手动设置
    #[serde(default)]
    pub tag_column_migrated: bool,
    pub recommend: bool,
    pub auto: bool,
    pub threshold: u8,
    #[serde(skip)]
    pub detected: HashMap<PathBuf, usize>,
}
impl Default for FolderViews {
    fn default() -> Self {
        Self {
            rules: vec![],
            templates: vec![],
            header_sets: Vec::new(),
            header_set: None,
            tag_column_migrated: true,
            recommend: true,
            auto: false,
            threshold: 70,
            detected: Default::default(),
        }
    }
}
#[test]
fn tag_preset_upgrade_runs_only_for_older_saved_views() {
    let old: FolderViews = serde_json::from_str(r#"{"rules":[]}"#).unwrap();
    assert!(!old.tag_column_migrated);
    let encoded = serde_json::to_string(&FolderViews::default()).unwrap();
    let current: FolderViews = serde_json::from_str(&encoded).unwrap();
    assert!(current.tag_column_migrated);
    assert!(old.header_columns().is_none());
    let mut custom = current;
    custom.header_sets.push((
        "daily".to_owned(),
        vec![DetailColumn {
            key: SortKey::Size,
            width: None,
        }],
    ));
    custom.header_set = Some("daily".to_owned());
    let reloaded: FolderViews =
        serde_json::from_str(&serde_json::to_string(&custom).unwrap()).unwrap();
    assert_eq!(reloaded.header_columns(), custom.header_columns());
}

impl FolderViews {
    pub fn header_index(&self) -> Option<usize> {
        let name = self.header_set.as_ref()?;
        self.header_sets.iter().position(|(label, _)| label == name)
    }
    pub fn header_columns(&self) -> Option<&[DetailColumn]> {
        Some(&self.header_sets[self.header_index()?].1)
    }
    pub fn rule(&self, path: &Path) -> Option<&FolderRule> {
        if !path.is_absolute() && !crate::is_virtual_location(path) {
            return None;
        }
        self.rules
            .iter()
            .rev()
            .filter_map(|r| {
                let score = match r.scope {
                    ViewScope::Here if path == r.view.path => (4, 0),
                    ViewScope::Tree if path.is_absolute() && path.starts_with(&r.view.path) => {
                        (3, r.view.path.as_os_str().len())
                    }
                    ViewScope::Category(n) if self.detected.get(path) == Some(&n) => (2, 0),
                    ViewScope::Global if path.is_absolute() => (1, 0),
                    _ => return None,
                };
                Some((score, r))
            })
            .max_by_key(|v| v.0)
            .map(|v| v.1)
    }
    pub fn save(&mut self, mut r: FolderRule) {
        if r.scope != ViewScope::Here {
            r.options.manual.clear();
            r.view.extra.manual = false;
        }
        self.rules.retain(|v| {
            v.scope != r.scope
                || matches!(r.scope, ViewScope::Here | ViewScope::Tree)
                    && v.view.path != r.view.path
        });
        self.rules.push(r);
    }
    pub fn detect(&mut self, path: &Path, entries: &[Entry]) -> Option<usize> {
        if self.detected.len() >= 512 && !self.detected.contains_key(path) {
            self.detected.clear();
        }
        self.detected.remove(path);
        if !self.recommend
            && !self.auto
            && !self
                .rules
                .iter()
                .any(|r| matches!(r.scope, ViewScope::Category(_)))
        {
            return None;
        }
        let mut counts = [0usize; 12];
        let mut total = 0;
        for f in entries.iter().take(512).filter(|e| e.kind == Kind::File) {
            total += 1;
            let ext = f
                .extension
                .as_deref()
                .and_then(|x| x.to_str())
                .unwrap_or_default()
                .to_ascii_lowercase();
            let n = match ext.as_str() {
                "exe" | "dll" | "msi" | "app" | "dmg" => 2,
                "docx" | "doc" | "xls" | "xlsx" | "ppt" | "pptx" | "pdf" | "odt" | "rtf" => 3,
                "mp3" | "flac" | "wav" | "ogg" | "m4a" | "aac" | "opus" | "wma" => 4,
                "mp4" | "mkv" | "avi" | "webm" | "mov" | "flv" | "m4v" | "wmv" => 5,
                "jpg" | "png" | "jpeg" | "bmp" | "webp" | "gif" | "tiff" | "heic" | "avif" => 6,
                "nef" | "cr2" | "cr3" | "dng" | "arw" | "raf" => 7,
                "zip" | "rar" | "7z" | "gz" | "tar" => 8,
                "rs" | "py" | "c" | "cpp" | "h" | "js" | "ts" | "java" | "cs" | "go" => 11,
                _ => continue,
            };
            counts[n] += 1;
        }
        let n = counts.iter().position(|&c| {
            c >= 2 && c * 100 >= total * usize::from(self.threshold.clamp(50, 100))
        })?;
        self.detected.insert(path.to_owned(), n);
        Some(n)
    }
}

mod filters;
pub use filters::FolderFilter;
#[test]
fn folder_rules_use_components_and_explicit_priority() {
    let root = std::env::temp_dir().join("xfm-views");
    let mut v = FolderViews::default();
    let rule = |path: &Path, scope| FolderRule {
        view: DirectoryView {
            path: path.into(),
            mode: 0,
            photo_group: 0,
            icon_size: 0,
            key: SortKey::Name,
            descending: false,
            extra: Default::default(),
            columns: vec![],
        },
        options: Default::default(),
        scope,
        label: String::new(),
    };
    v.save(rule(&root, ViewScope::Tree));
    v.save(rule(&root.join("a"), ViewScope::Tree));
    v.save(rule(&root, ViewScope::Global));
    assert_eq!(v.rule(&root.join("ab")).unwrap().view.path, root);
    assert_eq!(v.rule(&root.join("a/b")).unwrap().view.path, root.join("a"));
    v.save(rule(&root.join("a/b"), ViewScope::Here));
    assert_eq!(v.rule(&root.join("a/b")).unwrap().scope, ViewScope::Here);
    let json = serde_json::to_vec(&v).unwrap();
    assert_eq!(serde_json::from_slice::<FolderViews>(&json).unwrap(), v);
}

#[cfg(test)]
mod tests;
