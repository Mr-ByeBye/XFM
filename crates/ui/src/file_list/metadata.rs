use super::*;
use std::{collections::HashMap, path::PathBuf, sync::Arc};

#[derive(Default)]
pub(crate) struct Cache {
    values: HashMap<PathBuf, Value>,
    // 同一路径可能同时显示在两个面板, 刷新时各自的目录快照互不失效
    cloud: [HashMap<PathBuf, Value>; 3],
    busy: bool,
}
#[derive(Default)]
struct Value {
    stamp: (Option<SystemTime>, Option<u64>),
    cloud: Option<xfm_platform::CloudStatus>,
    snapshot: Option<std::sync::Weak<()>>,
    dimensions: String,
    duration: String,
    target: String,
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
        if file.details.attributes.is_some_and(|a| a.offline) && !file.symlink {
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
        Some(match key {
            SortKey::Dimensions => v.dimensions.clone(),
            SortKey::Duration => v.duration.clone(),
            SortKey::LinkTarget => v.target.clone(),
            _ => return None,
        })
    }
}
#[derive(Clone, Copy)]
enum Source {
    Image,
    Media,
    Shortcut,
    Cloud,
}
fn source(file: &Entry, cols: &[(SortKey, f32)]) -> Option<Source> {
    #[cfg(target_os = "macos")]
    {
        if !file.symlink
            && (file.details.attributes.is_some_and(|a| a.offline)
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
    if cfg!(windows) && !file.symlink && file.details.attributes.is_some_and(|a| a.link) {
        return Some(Source::Cloud);
    }
    if file.kind != Kind::File
        || file.symlink
        || file.details.attributes.is_some_and(|a| a.link || a.offline)
    {
        return None;
    }
    let shown = |key| cols.iter().any(|c| c.0 == key);
    let ext = file.extension.as_ref()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        #[cfg(target_os = "macos")]
        _ if shown(SortKey::LinkTarget) && ext == "alias" => Some(Source::Shortcut),
        #[cfg(windows)]
        "lnk" if shown(SortKey::LinkTarget) => Some(Source::Shortcut),
        "png" | "gif" | "jpg" | "jpeg" | "webp" | "bmp" | "tif" | "tiff" | "ico" | "avif"
            if shown(SortKey::Dimensions) =>
        {
            Some(Source::Image)
        }
        "mp3" | "flac" | "wav" | "ogg" | "m4a" | "aac" | "opus" | "wma"
            if shown(SortKey::Duration) =>
        {
            Some(Source::Media)
        }
        "mp4" | "avi" | "mkv" | "mov" | "webm" | "m4v" | "wmv" | "ts" | "mpg" | "mpeg" | "flv"
            if shown(SortKey::Duration) || shown(SortKey::Dimensions) =>
        {
            Some(Source::Media)
        }
        _ => None,
    }
}
fn read(file: &Entry, src: Source, api: &dyn xfm_platform::Platform) -> Value {
    let mut value = Value {
        stamp: (file.modified, file.size),
        ..Default::default()
    };
    if matches!(src, Source::Cloud) {
        value.cloud = api.cloud_status(&file.path);
        return value;
    }
    #[cfg(target_os = "macos")]
    if file.symlink && matches!(src, Source::Shortcut) {
        value.target = api.shortcut_target(&file.path).unwrap_or_default();
        return value;
    }
    if api.preview_access(&file.path) != xfm_platform::PreviewAccess::Local {
        return value;
    }
    match src {
        Source::Cloud => {}
        Source::Shortcut => value.target = api.shortcut_target(&file.path).unwrap_or_default(),
        Source::Image => {
            if let Ok((w, h)) = image::image_dimensions(&file.path) {
                value.dimensions = format!("{w} × {h}")
            }
        }
        Source::Media => {
            let token = Arc::new(());
            if let Some(report) =
                xfm_preview::media_info::read(&file.path, Arc::downgrade(&token), None)
            {
                for (key, text) in report.groups.into_iter().flat_map(|g| g.fields) {
                    match key.as_str() {
                        "Duration" if value.duration.is_empty() => {
                            value.duration = text.split('.').next().unwrap_or_default().to_owned()
                        }
                        "Resolution" if value.dimensions.is_empty() => value.dimensions = text,
                        _ => {}
                    }
                }
            }
        }
    }
    value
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
        let media = layout.cells.iter().any(|(k, _)| {
            matches!(
                k,
                SortKey::Dimensions | SortKey::Duration | SortKey::LinkTarget
            )
        });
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
                if cfg!(windows) && !media && !file.details.attributes.is_some_and(|a| a.link) {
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
                    self.metadata.get(file).is_some()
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
        let task = cx.background_spawn(async move {
            jobs.into_iter()
                .map(|(file, src)| {
                    let mut value = read(&file, src, api.as_ref());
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
                for (path, value) in results {
                    let cache = if value.snapshot.is_some() {
                        &mut v.metadata.cloud[id.index()]
                    } else {
                        &mut v.metadata.values
                    };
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
