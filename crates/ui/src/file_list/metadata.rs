use super::*;
mod git;
mod jobs;
mod properties;
use properties::read;
use std::{collections::HashMap, path::PathBuf, sync::Arc};

#[derive(Default)]
pub(crate) struct Cache {
    values: HashMap<PathBuf, Value>,
    // 同一路径可能同时显示在两个面板, 刷新时各自的目录快照互不失效
    cloud: [HashMap<PathBuf, Value>; 3],
    busy: bool,
    jobs: [Option<jobs::Job>; 3],
    git: [Option<git::Slot>; 3],
    git_worker: Option<git::Worker>,
}
#[derive(Default)]
struct Value {
    stamp: (Option<SystemTime>, Option<u64>),
    cloud: Option<xfm_platform::CloudStatus>,
    snapshot: Option<std::sync::Weak<()>>,
    fields: HashMap<SortKey, String>,
    counts: Option<std::sync::Weak<[Entry]>>,
}
impl Cache {
    fn get(&self, file: &Entry) -> Option<&Value> {
        self.values
            .get(&file.path)
            .filter(|v| v.stamp == (file.modified, file.size))
    }
    pub(super) fn cloud_label(
        &self,
        id: PaneId,
        file: &Entry,
        snapshot: &Arc<()>,
    ) -> Option<&'static str> {
        use xfm_platform::CloudStatus::*;
        #[cfg(target_os = "macos")]
        if file.details.attributes().is_some_and(|a| a.offline) && !file.symlink {
            return Some(xfm_core::tr("仅联机"));
        }
        let value = self.cloud[id.index()].get(&file.path)?;
        if !value.snapshot.as_ref()?.ptr_eq(&Arc::downgrade(snapshot)) {
            return None;
        }
        Some(xfm_core::tr(match value.cloud? {
            OnlineOnly => "仅联机",
            Partial => "按需下载",
            Synced => "已同步",
            Pinned => "始终保留在本机",
            NotSynced => "未同步",
        }))
    }
    pub(super) fn text(&self, key: SortKey, file: &Entry) -> Option<String> {
        let v = self.get(file)?;
        v.fields.get(&key).cloned()
    }
}
#[derive(Clone, Copy)]
enum Source {
    Image,
    Media,
    Shortcut,
    Cloud,
    Other,
}
fn source(file: &Entry, cols: &[(SortKey, f32)]) -> Option<Source> {
    #[cfg(target_os = "macos")]
    {
        if !file.symlink
            && (file.details.attributes().is_some_and(|a| a.offline)
                || file.path.components().any(|p| {
                    p.as_os_str() == "Mobile Documents" || p.as_os_str() == "CloudStorage"
                }))
        {
            return Some(Source::Cloud);
        }
        if file.symlink && cols.iter().any(|c| c.0 == SortKey::LinkTarget) {
            return Some(Source::Shortcut);
        }
    }
    if cfg!(windows) && !file.symlink && file.details.attributes().is_some_and(|a| a.link) {
        return Some(Source::Cloud);
    }
    if cfg!(windows)
        && file.kind == Kind::Directory
        && !file.symlink
        && !file
            .details
            .attributes()
            .is_some_and(|a| a.link || a.offline)
        && cols
            .iter()
            .any(|(key, _)| matches!(key, SortKey::Owner | SortKey::ShortName))
    {
        return Some(Source::Other);
    }
    if file.kind != Kind::File
        || file.symlink
        || file
            .details
            .attributes()
            .is_some_and(|a| a.link || a.offline)
    {
        return None;
    }
    let shown = |key| cols.iter().any(|c| c.0 == key);
    let ext = file
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let media = cols.iter().any(|(k, _)| {
        matches!(
            k,
            SortKey::Width
                | SortKey::Height
                | SortKey::Aspect
                | SortKey::AspectGroup
                | SortKey::Dimensions
        ) || xfm_core::FIELDS
            .iter()
            .any(|f| f.0 == *k && matches!(f.1, "音乐" | "视频"))
    });
    match ext.as_str() {
        #[cfg(target_os = "macos")]
        _ if shown(SortKey::LinkTarget) && ext == "alias" => Some(Source::Shortcut),
        #[cfg(windows)]
        "lnk" if shown(SortKey::LinkTarget) => Some(Source::Shortcut),
        "png" | "gif" | "jpg" | "jpeg" | "webp" | "bmp" | "tif" | "tiff" | "ico" | "avif"
            if media =>
        {
            Some(Source::Image)
        }
        "mp3" | "flac" | "wav" | "ogg" | "m4a" | "aac" | "opus" | "wma" if media => {
            Some(Source::Media)
        }
        "mp4" | "avi" | "mkv" | "mov" | "webm" | "m4v" | "wmv" | "ts" | "mpg" | "mpeg" | "flv"
            if media =>
        {
            Some(Source::Media)
        }
        _ if cols.iter().any(|c| c.0.metadata()) => Some(Source::Other),
        _ => None,
    }
}
impl Cache {
    fn merge(&mut self, path: PathBuf, mut value: Value) {
        if self.values.len() >= 32768 && !self.values.contains_key(&path) {
            self.values.clear()
        }
        if let Some(old) = self.values.get_mut(&path)
            && old.stamp == value.stamp
        {
            if value.counts.is_some() {
                old.counts = value.counts.take();
            }
            old.fields.extend(value.fields);
        } else {
            self.values.insert(path, value);
        }
    }
}
impl Workspace {
    pub(super) fn request_details(
        &mut self,
        id: PaneId,
        range: std::ops::Range<usize>,
        layout: &columns::Layout,
        cx: &mut Context<Self>,
    ) {
        if self.metadata.busy {
            return;
        }
        let Some(list) = self.pane(id).tab().visible() else {
            return;
        };
        let keys: Vec<_> = layout
            .cells
            .iter()
            .map(|c| c.0)
            .filter(|k| k.metadata())
            .collect();
        let media = !keys.is_empty();
        let local = crate::browser::drive_for(&self.browser.places, self.pane(id).tab().path())
            == Some(xfm_platform::DriveKind::Fixed);

        let local = local || self.cloud_path(self.pane(id).tab().path());
        if !media && !local {
            return;
        }
        let snapshot = Arc::downgrade(&list.snapshot);
        let jobs = range
            .filter_map(|row| {
                let file = list.entry(row)?;
                if cfg!(windows) && !media && !file.details.attributes().is_some_and(|a| a.link) {
                    return None;
                }
                let src = source(file, &layout.cells)?;
                if matches!(src, Source::Cloud) && !local {
                    return None;
                }
                let loaded = if matches!(src, Source::Cloud) {
                    self.metadata.cloud[id.index()]
                        .get(&file.path)
                        .and_then(|v| v.snapshot.as_ref())
                        .is_some_and(|s| s.ptr_eq(&snapshot))
                } else {
                    self.metadata
                        .get(file)
                        .is_some_and(|v| keys.iter().all(|k| v.fields.contains_key(k)))
                };
                if loaded {
                    return None;
                }
                Some((file.clone(), src))
            })
            .take(4)
            .collect::<Vec<_>>();
        if jobs.is_empty() {
            return;
        }
        self.metadata.busy = true;
        let api = self.browser.platform.clone();
        let current = snapshot.clone();
        let task = cx.background_spawn(async move {
            jobs.into_iter()
                .map(|(file, src)| {
                    let mut value = read(&file, src, api.as_ref(), &keys);
                    if matches!(src, Source::Cloud) {
                        value.snapshot = Some(snapshot.clone());
                    }
                    (file.path, value)
                })
                .collect::<Vec<_>>()
        });
        cx.spawn(async move |weak, cx| {
            let results = task.await;
            let _ = weak.update(cx, |v, cx| {
                v.metadata.busy = false;
                if v.pane(id)
                    .tab()
                    .visible()
                    .is_none_or(|l| !current.ptr_eq(&Arc::downgrade(&l.snapshot)))
                {
                    cx.notify();
                    return;
                }
                for (path, value) in results {
                    if value.snapshot.is_none() {
                        v.metadata.merge(path, value);
                        continue;
                    }
                    let cache = &mut v.metadata.cloud[id.index()];
                    if cache.len() >= 2048 {
                        cache.clear()
                    }
                    cache.insert(path, value);
                }
                cx.notify()
            });
        })
        .detach()
    }
}
