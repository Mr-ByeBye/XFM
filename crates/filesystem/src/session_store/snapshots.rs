//! 手动备份和自动备份共用分组边界, 还原时按相同边界覆盖当前会话
use super::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use xfm_core::backup_groups as group;
pub use xfm_core::backup_groups::{ALL, HISTORY, SHARE};
use xfm_core::tr;
const _: () = assert!(ALL.count_ones() as usize == LABELS.len());
pub const LABELS: [&str; 11] = [
    "软件设置",
    "工具栏和快捷键",
    "窗口和分栏布局",
    "目录视图配置",
    "首页和收藏夹",
    "工作区和标签页分组",
    "当前打开的标签页",
    "文件标签和颜色标记",
    "批量重命名预设",
    "网络存储",
    "浏览和使用历史",
];

#[derive(Clone)]
pub struct Import {
    pub scope: u16,
    pub legacy: bool,
    pub sharing: bool,
    pub version: String,
    pub platform: String,
    pub created: String,
    data: Session,
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        tr("备份内容不完整, 已损坏或版本不受支持"),
    )
}

// 共享预设只拷贝允许公开的字段, 未提供的字段在接收端保持不变
fn merge(current: &Session, source: &Session, mask: u16, sharing: bool) -> Session {
    let mut result = if mask & group::SETTINGS != 0 && !sharing {
        source.clone()
    } else {
        current.clone()
    };
    macro_rules! fields {
        ($from:expr; $($($key:ident).+),+ )=>{$(result.$($key).+ = $from.$($key).+.clone();)+};
    }
    if sharing && mask & group::SETTINGS != 0 {
        fields!(source; theme,windows_title_path,windows_hide_menu,windows_title_path_left,windows_title_folder_icon,windows_file_icons,windows_taskbar_folder_name,windows_taskbar_folder_icon,desktop.language,desktop.quick_preview,desktop.view_zoom_wheel,desktop.view.color_icons,desktop.view.pane_glow,desktop.view.menu_color_icons,desktop.view.hide_menu_icons,desktop.view.ui_scale,desktop.view.double_click_close,desktop.view.tab_close,desktop.view.tab_outlines,desktop.view.tab_plus_at_end,desktop.view.hidden_count,desktop.view.full_row_selection,desktop.view.double_click_up,desktop.view.hide_lines,desktop.view.hide_stripes,desktop.view.sidebar_layout,desktop.sidebar_right,desktop.show_capacity);
    }
    macro_rules! group {
        ($bit:expr; $($($key:ident).+),+ )=>{
            let from=if mask&$bit!=0{source}else{current};
            fields!(from; $($($key).+),+);
        };
    }
    group!(group::TOOLBAR;toolbar,desktop.shortcuts,desktop.view_keys,desktop.quick_tools.footer,desktop.view.tab_display,desktop.view.hide_column_button,desktop.view.hide_tree_button);
    group!(group::LAYOUT;window,preview_window,popup_windows,dialog_offsets,media_windows,dual,sidebar_visible,sidebar_width,split,stacked,stacked_split,file_scrollbar,desktop.view.vertical_tabs,desktop.view.level_tabs,desktop.view.tab_opening,desktop.view.ghost_crumbs,desktop.view.tab_sides,desktop.view.tab_widths);
    #[cfg(windows)]
    group!(group::LAYOUT;desktop.view.drive_label);
    group!(group::FOLDERS;desktop.view.detail_columns,desktop.view.directory_views,desktop.view.folders,desktop.header_menu);
    group!(group::HOME;favorites,home_directory,desktop.dashboard,hidden_common_places);
    group!(group::WORKSPACES;workspaces,tab_groups);
    group!(group::TABS;panes,active);
    group!(group::TAGS;file_marks,desktop.quick_tools.tags,desktop.quick_tools.disable_tags,desktop.quick_tools.tag_menu_initialized,desktop.quick_tools.previous_tag_display,desktop.quick_tools.tag_display,desktop.quick_tools.hide_tags,desktop.quick_tools.fold_tags);
    group!(group::RENAME;rename_presets);
    group!(group::NETWORK;desktop.network_locations,desktop.cloud_bookmarks,desktop.bucket_profiles,desktop.hidden_clouds,desktop.network_layout,desktop.network_add_collapsed,desktop.search.remote_drives);
    group!(group::HISTORY;recent_files,desktop.dashboard.visits,desktop.quick_tools.recent,desktop.quick_tools.searches);
    // 最近文件与记录开关属于同一组, 只还原设置不能让启动时丢弃本地历史
    result.desktop.view.remember_files = if mask & HISTORY == 0 {
        current.desktop.view.remember_files
    } else {
        source.desktop.view.remember_files || !source.recent_files.is_empty()
    };
    // 备份位置, 本机授权与免确认偏好不从外部文件继承
    fields!(current;desktop.backup,desktop.skip_delete_prompt,desktop.delete_mode,desktop.delete_with_enter,
        desktop.allow_nonempty_without_prompt,desktop.confirm_move,desktop.verify_copy,
        desktop.terminal_direct,desktop.alternate_shell,desktop.view.external,desktop.view.auto_install,desktop.view.check_updates,
        desktop.ignored_update,desktop.search.index_parent,desktop.view.window_generation);
    // 还原外部键位时不能让新增的危险绑定沿用本机免确认授权
    if mask & group::TOOLBAR != 0 {
        for id in [
            "DeleteSelected",
            "FastDelete",
            "PermanentDelete",
            "RecycleSelected",
        ] {
            if result.desktop.shortcuts.get(id) != current.desktop.shortcuts.get(id) {
                result.desktop.skip_delete_prompt = [false; 3];
                result.desktop.allow_nonempty_without_prompt = false;
            }
        }
    }
    fields!(current;desktop.git_enabled,desktop.git_executable);
    #[cfg(windows)]
    fields!(current;desktop.confirm_external_same_volume,desktop.view.allow_multiple,menu_blocked,menu_checked);
    result
}

impl Import {
    pub fn recording_change(&self, current: bool, mask: u16) -> Option<bool> {
        let value = self.data.desktop.view.remember_files || !self.data.recent_files.is_empty();
        (mask & HISTORY != 0 && current != value).then_some(value)
    }
    pub fn apply(&self, current: &Session, mask: u16) -> io::Result<Session> {
        if mask == 0 || mask & !self.scope != 0 {
            return Err(invalid());
        }
        let result = merge(current, &self.data, mask, self.sharing);
        encode(&result)?;
        Ok(result)
    }
}

#[derive(Serialize, Deserialize)]
struct Package {
    format: u8,
    scope: u16,
    sharing: bool,
    version: String,
    platform: String,
    created: String,
    series: String,
    digest: String,
    session: serde_json::Value,
}
impl Package {
    fn hash(&self, mut bytes: Vec<u8>) -> io::Result<String> {
        // 校验时复用刚读完的文件缓冲区, 序列化的字段和顺序保持不变
        bytes.clear();
        serde_json::to_writer(
            &mut bytes,
            &(
                self.format,
                self.scope,
                self.sharing,
                &self.version,
                &self.platform,
                &self.created,
                &self.series,
                &self.session,
            ),
        )?;
        Ok(Sha256::digest(bytes)
            .iter()
            .map(|v| format!("{v:02x}"))
            .collect())
    }
}
fn read(path: &Path) -> io::Result<Package> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() || meta.len() > MAX_BYTES * 2 {
        return Err(invalid());
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize + 1);
    File::open(path)?
        .take(MAX_BYTES * 2 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_BYTES * 2 {
        return Err(invalid());
    }
    // 直接构造备份包, 避免把整份会话先解析成 Value 再递归复制到包内
    let Ok(p) = serde_json::from_slice::<Package>(&bytes) else {
        let value: serde_json::Value = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
        if value.get("format").is_some()
            || value["version"] != SESSION_VERSION
            || !value["panes"].is_array()
            || !value["toolbar"].is_object()
            || !(value["windows_preferences"].is_object() || value["desktop"].is_object())
        {
            return Err(invalid());
        }
        return Ok(Package {
            format: 0,
            scope: ALL,
            sharing: false,
            version: tr("旧版配置").into(),
            platform: if value.get("windows_preferences").is_some() {
                "windows"
            } else {
                "macos"
            }
            .into(),
            created: String::new(),
            series: String::new(),
            digest: String::new(),
            session: value,
        });
    };
    if p.format != 1
        || p.scope == 0
        || p.scope & !ALL != 0
        || p.sharing && p.scope & !SHARE != 0
        || p.digest != p.hash(bytes)?
        || p.session["version"] != SESSION_VERSION
    {
        return Err(invalid());
    }
    Ok(p)
}
pub fn inspect(path: &Path) -> io::Result<Import> {
    let mut p = read(path)?;
    if p.platform != std::env::consts::OS {
        let (outer, inner) = if cfg!(windows) {
            ("windows_preferences", "windows")
        } else {
            ("desktop", "view")
        };
        let mut prefs = p.session[if cfg!(windows) {
            "desktop"
        } else {
            "windows_preferences"
        }]
        .take();
        if !prefs.is_object() {
            return Err(invalid());
        }
        prefs[inner] = prefs[if cfg!(windows) { "view" } else { "windows" }].take();
        p.session[outer] = prefs;
        p.scope &= SHARE;
        p.sharing = true;
    }
    if p.scope == 0 || !p.session["panes"].is_array() || !p.session["toolbar"].is_object() {
        return Err(invalid());
    }
    let mut data: Session = serde_json::from_value(p.session).map_err(|_| invalid())?;
    for profile in &mut data.desktop.bucket_profiles {
        // 导入仅保留连接说明, 不自动调用凭据库或信任外部文件中的指纹
        profile.remembered = false;
        if let Some(ssh) = &mut profile.ssh {
            ssh.host_key.clear();
            if matches!(ssh.identity, xfm_core::SshIdentity::PrivateKey(_)) {
                ssh.identity = xfm_core::SshIdentity::Password
            }
        }
    }
    Ok(Import {
        legacy: p.format == 0,
        scope: p.scope,
        sharing: p.sharing,
        version: p.version,
        platform: p.platform,
        created: p.created,
        data,
    })
}
pub fn history(dir: &Path) -> io::Result<Vec<PathBuf>> {
    list_history(dir, false)
}
fn list_history(dir: &Path, auto_only: bool) -> io::Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if auto_only && !name.starts_with("XFM-auto-") {
            continue;
        }
        if ["XFM-auto-", "XFM-session-", "XFM-export-", "XFM-before-"]
            .iter()
            .any(|s| name.starts_with(s))
            && name.ends_with(".json")
            && entry.file_type()?.is_file()
        {
            paths.push((
                std::cmp::Reverse(entry.metadata().and_then(|v| v.modified()).ok()),
                entry.path(),
            ))
        }
    }
    paths.sort_unstable();
    Ok(paths.into_iter().map(|(_, p)| p).collect())
}
pub fn series() -> String {
    Sha256::digest(format!(
        "{:?}-{}",
        std::time::SystemTime::now(),
        std::process::id()
    ))
    .iter()
    .map(|v| format!("{v:02x}"))
    .collect()
}
#[derive(PartialEq, Clone, Copy)]
pub enum Kind {
    Auto,
    Manual,
    Before,
}
pub fn export(s: &Session, dir: &Path, kind: Kind) -> io::Result<PathBuf> {
    export_report(s, dir, kind).map(|out| out.path)
}
pub struct ExportReport {
    pub path: PathBuf,
    pub cleanup_failed: bool,
}
pub fn export_report(s: &Session, dir: &Path, kind: Kind) -> io::Result<ExportReport> {
    let plan = &s.desktop.backup;
    let sharing = kind != Kind::Before && plan.sharing;
    let scope = if kind == Kind::Before {
        ALL
    } else if sharing {
        SHARE
    } else {
        plan.scope
    };
    if !dir.is_absolute() || scope == 0 || scope & !ALL != 0 {
        return Err(invalid());
    }
    let mut data = merge(&Session::default(), s, scope, sharing);
    data.desktop.skip_delete_prompt = [false; 3];
    for profile in &mut data.desktop.bucket_profiles {
        profile.remembered = false;
    }
    let now = chrono::Local::now();
    let mut p = Package {
        format: 1,
        scope,
        sharing,
        version: format!(
            "v{}{:0>4}{:0>2}",
            env!("CARGO_PKG_VERSION_MAJOR"),
            env!("CARGO_PKG_VERSION_MINOR"),
            env!("CARGO_PKG_VERSION_PATCH")
        ),
        platform: std::env::consts::OS.into(),
        created: now.to_rfc3339(),
        series: if kind == Kind::Auto {
            plan.series.clone()
        } else {
            String::new()
        },
        digest: String::new(),
        session: serde_json::to_value(&data)?,
    };
    encode(&data)?;
    p.digest = p.hash(Vec::new())?;
    let auto = kind == Kind::Auto && !p.series.is_empty();
    if auto && !(1..=500).contains(&plan.keep) {
        return Err(invalid());
    }
    let keep = usize::from(plan.keep);
    let paths = if auto {
        list_history(dir, true)?
    } else {
        Vec::new()
    };
    let mut own = Vec::new();
    let mut reuse = None;
    // 未达保留上限时只需核验最新快照. 可能需清理时才核实同一来源的有效副本数
    for (index, path) in paths.iter().enumerate() {
        // 不将已排除的其他来源或损坏备份计入剩余候选数
        if own.len() + (paths.len() - index) + usize::from(reuse.is_none()) <= keep
            && (!own.is_empty() || !plan.skip_unchanged)
        {
            break;
        }
        if let Ok(old) = read(path)
            && old.series == p.series
            && old.format == 1
        {
            if own.is_empty()
                && plan.skip_unchanged
                && old.scope == scope
                && old.sharing == sharing
                && old.session == p.session
            {
                reuse = Some(path.clone());
            }
            own.push((path, old.digest));
        }
    }
    let remaining = keep.saturating_sub(usize::from(reuse.is_none()));
    let path = if let Some(path) = reuse {
        path
    } else {
        let bytes = serde_json::to_vec_pretty(&p)?;
        if bytes.len() as u64 > MAX_BYTES * 2 {
            return Err(invalid());
        }
        let mut temp = Builder::new().prefix(".xfm-").tempfile_in(dir)?;
        temp.write_all(&bytes)?;
        temp.as_file().sync_all()?;
        let prefix = match kind {
            Kind::Auto => "auto",
            Kind::Manual => "export",
            Kind::Before => "before",
        };
        let name = format!(
            "XFM-{prefix}-{}-{}.json",
            now.format("%Y%m%d-%H%M%S"),
            &p.digest[..12]
        );
        let path = dir.join(name);
        temp.persist_noclobber(&path).map_err(|e| e.error)?;
        if own.len() > remaining && read(&path)?.digest != p.digest {
            return Err(invalid());
        }
        path
    };
    let mut cleanup_failed = false;
    for (old, digest) in own.into_iter().skip(remaining) {
        if old.file_name().is_some_and(|v| {
            v.to_string_lossy()
                .ends_with(&format!("-{}.json", &digest[..12]))
        }) && read(old).is_ok_and(|item| item.digest == digest && item.series == p.series)
        {
            cleanup_failed |= fs::remove_file(old).is_err();
        }
    }
    Ok(ExportReport {
        path,
        cleanup_failed,
    })
}
const EXIT_WARNING: &str = "backup-exit-status-v1";
pub fn save_exit_status(root: &Path, status: &str) -> io::Result<()> {
    atomic_write(root, &root.join(EXIT_WARNING), status.as_bytes())
}
pub(super) fn exit_warning(root: &Path) -> Option<&'static str> {
    match read_bytes(&root.join(EXIT_WARNING)).ok()??.as_slice() {
        b"pending" | b"failed" => Some(tr("上次退出时备份失败, 请检查备份目录")),
        b"cleanup" => Some(tr("备份成功, 部分旧备份未能清理")),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_icons_are_restored_only_with_settings() {
        let current = Session::default();
        let mut source = Session::default();
        source.desktop.view.hide_menu_icons = true;
        for sharing in [true, false] {
            assert!(
                merge(&current, &source, group::SETTINGS, sharing)
                    .desktop
                    .view
                    .hide_menu_icons
            );
            assert!(
                !merge(&current, &source, group::LAYOUT, sharing)
                    .desktop
                    .view
                    .hide_menu_icons
            );
        }
    }

    fn sample() -> Session {
        let mut s = Session::default();
        s.desktop.language = "ja-JP".into();
        s.desktop
            .network_locations
            .push(PathBuf::from("private-server"));
        s.desktop.quick_tools.tags.push(("private-tag".into(), 1));
        s.desktop.quick_tools.recent.push("private-search".into());
        s.home_directory = Some(PathBuf::from("private-home"));
        s.desktop.skip_delete_prompt = [true; 3];
        s
    }
    #[test]
    fn import_never_replaces_local_safety_preferences() {
        let dir = tempfile::tempdir().unwrap();
        let mut source = sample();
        source.desktop.delete_mode = xfm_core::DeleteMode::Permanent;
        source.desktop.allow_nonempty_without_prompt = true;
        source.desktop.view.auto_install = true;
        source.desktop.terminal_direct = true;
        source.desktop.git_enabled = true;
        source.desktop.git_executable = Some(dir.path().join("git.exe"));
        let current = Session::default();
        for file in [export(&source, dir.path(), Kind::Manual).unwrap(), {
            let f = dir.path().join("legacy.json");
            fs::write(&f, encode(&source).unwrap()).unwrap();
            f
        }] {
            let import = inspect(&file).unwrap();
            let result = import.apply(&current, ALL).unwrap();
            assert_eq!(
                result.desktop.git_executable,
                current.desktop.git_executable
            );
            assert_eq!(result.desktop.git_enabled, current.desktop.git_enabled);
            assert_eq!(result.desktop.delete_mode, current.desktop.delete_mode);
            assert_eq!(
                result.desktop.skip_delete_prompt,
                current.desktop.skip_delete_prompt
            );
            assert_eq!(
                result.desktop.terminal_direct,
                current.desktop.terminal_direct
            );
            assert!(
                !result.desktop.allow_nonempty_without_prompt && !result.desktop.view.auto_install
            );
        }
        source
            .desktop
            .shortcuts
            .insert("PermanentDelete".into(), "delete".into());
        let f = export(&source, dir.path(), Kind::Manual).unwrap();
        assert_eq!(
            inspect(&f)
                .unwrap()
                .apply(&current, 2)
                .unwrap()
                .desktop
                .skip_delete_prompt,
            [false; 3]
        );
    }
    #[test]
    fn selective_roundtrip_preserves_unspecified_groups() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = sample();
        s.desktop.backup.scope = 1 | 128;
        let file = export(&s, dir.path(), Kind::Manual).unwrap();
        let text = fs::read_to_string(&file).unwrap();
        for item in ["private-server", "private-search", "private-home"] {
            assert!(!text.contains(item), "{item}")
        }
        let package = inspect(&file).unwrap();
        let mut current = Session {
            dual: false,
            ..Default::default()
        };
        current
            .desktop
            .network_locations
            .push(PathBuf::from("keep"));
        let result = package.apply(&current, 128).unwrap();
        assert_eq!(result.desktop.quick_tools.tags, s.desktop.quick_tools.tags);
        assert_eq!(result.desktop.language, current.desktop.language);
        assert_eq!(
            result.desktop.network_locations,
            current.desktop.network_locations
        );
        assert!(!result.dual);
        assert_eq!(
            result.desktop.skip_delete_prompt,
            current.desktop.skip_delete_prompt
        );
        assert!(package.apply(&current, 512).is_err());
        assert!(package.apply(&current, 0).is_err());
    }
    #[test]
    fn share_excludes_personal_data_and_tampering_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = sample();
        s.desktop.backup.sharing = true;
        s.desktop.view.pane_glow.light = 36;
        s.desktop.view.theme_schedule.mode = xfm_core::ThemeCycle::Solar;
        s.desktop.view.theme_schedule.location = Some([307, 1041]);
        s.toolbar
            .move_tab_button(xfm_core::TabButton::Tree, xfm_core::TabButton::Display);
        let file = export(&s, dir.path(), Kind::Manual).unwrap();
        let text = fs::read_to_string(&file).unwrap();
        assert!(!text.contains("private-"));
        let result = inspect(&file)
            .unwrap()
            .apply(&Session::default(), SHARE)
            .unwrap();
        assert_eq!(result.desktop.language, "ja-JP");
        assert_eq!(result.desktop.view.pane_glow.light, 36);
        assert_eq!(result.desktop.view.theme_schedule.location, None);
        assert_eq!(result.toolbar.tab_buttons(), s.toolbar.tab_buttons());
        fs::write(&file, text.replace("ja-JP", "en-US")).unwrap();
        assert!(inspect(&file).is_err());
        fs::write(&file, "{}").unwrap();
        assert!(inspect(&file).is_err());
    }
    #[test]
    fn old_session_and_rollback_can_be_imported() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = sample();
        s.desktop.backup.directory = Some(dir.path().into());
        let file = SessionStore::export_snapshot(&s, "20261226-090000").unwrap();
        for file in [file, export(&s, dir.path(), Kind::Before).unwrap()] {
            let v = inspect(&file)
                .unwrap()
                .apply(&Session::default(), ALL)
                .unwrap();
            assert_eq!(v.desktop.network_locations, s.desktop.network_locations);
            assert_eq!(v.desktop.quick_tools.tags, s.desktop.quick_tools.tags);
        }
    }
    #[test]
    fn smaller_retention_applies_to_unchanged_exports() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = sample();
        s.desktop.backup.series = series();
        let mut last = PathBuf::new();
        for n in 0..5 {
            s.desktop.quick_tools.recent = vec![n.to_string()];
            last = export(&s, dir.path(), Kind::Auto).unwrap();
            File::options()
                .write(true)
                .open(&last)
                .unwrap()
                .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(10000 + n))
                .unwrap();
        }
        s.desktop.backup.keep = 2;
        assert_eq!(export(&s, dir.path(), Kind::Auto).unwrap(), last);
        assert_eq!(history(dir.path()).unwrap().len(), 2);
        s.desktop.backup.keep = 0;
        assert!(export(&s, dir.path(), Kind::Auto).is_err());
        assert_eq!(history(dir.path()).unwrap().len(), 2);
    }

    #[test]
    fn history_and_recording_survive_selective_restore_together() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = sample();
        s.desktop.view.remember_files = true;
        s.recent_files = std::sync::Arc::new(vec![xfm_core::FileUse {
            path: dir.path().join("a"),
            opens: 1,
            last_opened: None,
            size: None,
        }]);
        let off = Session::default();
        for (here, src, mask) in [(&off, &s, HISTORY), (&s, &off, 1)] {
            let package = inspect(&export(src, dir.path(), Kind::Manual).unwrap()).unwrap();
            let next = package.apply(here, mask).unwrap();
            assert!(next.desktop.view.remember_files);
            assert_eq!(next.recent_files, s.recent_files);
        }
    }

    #[test]
    fn retention_leaves_manual_foreign_and_changed_files() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = sample();
        s.desktop.backup.series = series();
        s.desktop.backup.keep = 1;
        let save = |s: &Session| export(s, dir.path(), Kind::Auto).unwrap();
        let foreign = save(&s);
        s.desktop.backup.series = series();
        let manual = export(&s, dir.path(), Kind::Manual).unwrap();
        let changed = save(&s);
        assert_eq!(changed, save(&s));
        fs::write(&changed, b"edited").unwrap();
        let first = save(&s);
        s.desktop.language = "en-US".into();
        let second = save(&s);
        assert!(!first.exists());
        for path in [second, manual, changed, foreign] {
            assert!(path.exists())
        }
    }
}
