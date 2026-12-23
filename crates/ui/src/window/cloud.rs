//! 云盘只是本机目录的入口. 账号, 同步和按需下载仍由已安装的客户端负责.
use super::*;
use std::time::Duration;
use xfm_core::{CloudBookmark, tr};
use xfm_platform::CloudRoot;

mod controls;
#[cfg(test)]
mod tests;

#[derive(Clone, Default, PartialEq)]
struct Links {
    saved: Vec<CloudBookmark>,
    hidden: Vec<String>,
}

#[derive(Default)]
struct Catalog {
    roots: Vec<CloudRoot>,
    icons: CloudIcons,
    missing: Vec<CloudRoot>,
    links: Links,
    scanning: bool,
    failed: bool,
}
impl gpui::Global for Catalog {}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Row {
    pub path: PathBuf,
    pub label: String,
    pub offline: bool,
    registration: Option<String>,
    bookmark: Option<CloudBookmark>,
}

#[derive(Default)]
pub(crate) struct State {
    pub rows: Vec<Row>,
    registered: Vec<PathBuf>,
    icons: CloudIcons,
    busy: bool,
    failed: Vec<PathBuf>,
}

type CloudIcons = std::collections::HashMap<PathBuf, Arc<gpui::RenderImage>>;

impl State {
    pub(crate) fn root(&self, path: &Path) -> Option<&Row> {
        self.rows
            .iter()
            .find(|row| !row.offline && same(&row.path, path))
    }
    pub(crate) fn ancestor(&self, path: &Path) -> Option<&Row> {
        if self.rows.is_empty() {
            return None;
        }
        path.ancestors().find_map(|p| self.root(p))
    }
    pub(crate) fn path_parts<'a>(&self, path: &'a Path) -> (Option<&Row>, Vec<&'a Path>) {
        let mut parts = Vec::new();
        let mut cloud = None;
        for part in path.ancestors().filter(|p| !p.as_os_str().is_empty()) {
            parts.push(part);
            if let Some(row) = self.root(part) {
                cloud = Some(row);
                break;
            }
        }
        parts.reverse();
        (cloud, parts)
    }
    pub(crate) fn glyph(&self, row: &Row, size: f32) -> gpui::AnyElement {
        if !row.offline
            && let Some(image) = self.icons.get(&row.path)
        {
            return gpui::img(image.clone())
                .size(px(size))
                .flex_none()
                .into_any_element();
        }
        crate::icons::icon("cloud")
            .size(px(size))
            .into_any_element()
    }
    pub(crate) fn tab_title(&self, tab: &crate::tab::DirectoryTab) -> String {
        if tab.alias.is_empty()
            && tab.analysis.is_none()
            && let Some(row) = self.root(tab.path())
        {
            return row.label.clone();
        }
        tab.title()
    }
}

// 仅在云盘发现后后台读取已注册根目录的系统图标, 不请求缩略图或扫描云端文件.
fn root_icons(platform: &dyn Platform, roots: &[CloudRoot]) -> CloudIcons {
    let read = |path: PathBuf| {
        crate::icons::file::native(
            platform,
            &xfm_platform::FileIconKind::Preview {
                path,
                modified: None,
                bytes: None,
                pixels: 48,
                image: xfm_platform::PreviewImage::SystemIcon,
            },
        )
    };
    if roots.is_empty() {
        return CloudIcons::new();
    }
    // 部分服务只返回通用文件夹图标. 用本地程序目录作比较, 此时保留云盘图标.
    let generic = std::env::current_exe()
        .ok()
        .and_then(|exe| read(exe.parent()?.to_owned()));
    roots
        .iter()
        .take(128)
        .filter_map(|root| {
            let image = read(root.path.clone())?;
            if generic.as_ref().is_some_and(|g| g.bgra == image.bgra)
                || image.size > 256
                || image.size == 0
            {
                return None;
            }
            let pixels = image::RgbaImage::from_raw(image.size, image.size, image.bgra)?;
            Some((
                root.path.clone(),
                Arc::new(gpui::RenderImage::new([image::Frame::new(pixels)])),
            ))
        })
        .collect()
}

pub(crate) fn same(a: &Path, b: &Path) -> bool {
    a == b || cfg!(windows) && a.as_os_str().eq_ignore_ascii_case(b.as_os_str())
}

fn within(path: &Path, base: &Path) -> bool {
    path.ancestors().any(|p| same(p, base))
}

fn provider(root: &CloudRoot) -> String {
    if root.provider.is_empty() {
        tr("云盘").into()
    } else {
        root.provider.clone()
    }
}

fn local_name(path: &Path) -> String {
    path.file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.contains('@'))
        .map(str::to_owned)
        .unwrap_or_else(|| {
            if path.parent().is_none() {
                path.display().to_string()
            } else {
                tr("云盘").into()
            }
        })
}

impl Catalog {
    fn replace(&mut self, roots: Vec<CloudRoot>) {
        // 断开后仅在本次运行中保留自动入口. 新账号接管同一路径时绝不继承旧账号的别名.
        self.missing.append(&mut self.roots);
        self.missing.retain(|old| {
            !roots
                .iter()
                .any(|new| new.registration == old.registration || same(&old.path, &new.path))
        });
        if self.missing.len() > 128 {
            self.missing.drain(..self.missing.len() - 128);
        }
        self.roots = roots;
    }

    fn rows(&self, failed: &[PathBuf]) -> Vec<Row> {
        let mut rows = Vec::new();
        for b in self.links.saved.iter().take(64) {
            let matching = self.roots.iter().find(|r| same(&r.path, &b.path));
            let mismatch = match &b.registration {
                Some(id) => !matching.is_some_and(|r| r.registration == *id),
                None => false,
            };
            let label = if mismatch && matching.is_some() {
                tr("原云盘").to_owned()
            } else if !b.alias.is_empty() {
                b.alias.clone()
            } else {
                matching
                    .map(provider)
                    .unwrap_or_else(|| local_name(&b.path))
            };
            rows.push(Row {
                path: b.path.clone(),
                label,
                offline: mismatch,
                registration: b
                    .registration
                    .clone()
                    .or_else(|| matching.map(|r| r.registration.clone())),
                bookmark: Some(b.clone()),
            });
        }
        for (items, offline) in [(&self.roots, false), (&self.missing, true)] {
            for r in items {
                if self.links.hidden.contains(&r.registration)
                    || rows.iter().any(|row| same(&row.path, &r.path))
                {
                    continue;
                }
                rows.push(Row {
                    path: r.path.clone(),
                    label: provider(r),
                    offline,
                    registration: Some(r.registration.clone()),
                    bookmark: None,
                });
            }
        }
        let mut counts = std::collections::HashMap::new();
        for row in &mut rows {
            row.offline |= failed.iter().any(|p| same(p, &row.path));
            let n = counts.entry(row.label.clone()).or_insert(0usize);
            *n += 1;
            if *n > 1 {
                row.label.push_str(&format!(" ({n})"));
            }
        }
        rows
    }
}

impl Workspace {
    pub(crate) fn tab_title(&self, tab: &crate::tab::DirectoryTab) -> String {
        if tab.alias.is_empty()
            && tab.analysis.is_none()
            && xfm_core::is_network(tab.path())
            && let Some(name) = tab.network.tab_name(&self.desktop.bucket_profiles)
        {
            return name;
        }
        self.browser.clouds.tab_title(tab)
    }

    pub(crate) fn caption_path(&self) -> String {
        let tab = self.pane(self.active).tab();
        if xfm_core::is_network(tab.path()) {
            return tab.network.caption(&self.desktop.bucket_profiles);
        }
        if let Some(root) = self.browser.clouds.ancestor(tab.path()) {
            let mut name = root.label.clone();
            let mut parts = tab
                .path()
                .ancestors()
                .take_while(|p| !same(p, &root.path))
                .filter_map(Path::file_name)
                .collect::<Vec<_>>();
            while let Some(part) = parts.pop() {
                name.push_str(" > ");
                name.push_str(&part.to_string_lossy());
            }
            return name;
        }
        tab.address()
    }

    pub(crate) fn watch_clouds(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let first = cx.try_global::<Catalog>().is_none();
        if first {
            let links = Links {
                saved: self.desktop.cloud_bookmarks.clone(),
                hidden: self.desktop.hidden_clouds.clone(),
            };
            cx.set_global(Catalog {
                links,
                ..Default::default()
            });
        }
        self.sync_clouds(window, cx);
        cx.observe_global_in::<Catalog>(window, Self::sync_clouds)
            .detach();
        if first {
            // 首屏不等待系统云盘枚举, 新窗口直接共享已完成或进行中的枚举.
            window.on_next_frame(|_, cx| {
                cx.spawn(async move |cx| {
                    gpui::Timer::after(Duration::from_millis(1250)).await;
                    let _ = cx.update(|cx| {
                        if let Some(handle) = main_window(cx) {
                            let _ = handle.update(cx, |root, _, cx| {
                                if let Some(owner) = main_view(root, cx) {
                                    owner.update(cx, |ws, cx| ws.refresh_clouds(false, cx));
                                }
                            });
                        }
                    });
                })
                .detach();
            });
        }
    }

    fn sync_clouds(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let data = cx.global::<Catalog>();
        let links = &data.links;
        let old = &mut self.browser.clouds.icons;
        let icons_changed = old.len() != data.icons.len()
            || old.iter().any(|(path, image)| {
                !data
                    .icons
                    .get(path)
                    .is_some_and(|next| Arc::ptr_eq(next, image))
            });
        if icons_changed {
            for image in old.values() {
                let _ = w.drop_image(image.clone());
            }
            old.clone_from(&data.icons);
        }
        self.browser.clouds.registered = data.roots.iter().map(|r| r.path.clone()).collect();
        let changed = self.desktop.cloud_bookmarks != links.saved
            || self.desktop.hidden_clouds != links.hidden;
        if changed {
            self.desktop.cloud_bookmarks.clone_from(&links.saved);
            self.desktop.hidden_clouds.clone_from(&links.hidden);
            self.remember(w);
        }
        let rows = data.rows(&self.browser.clouds.failed);
        if rows != self.browser.clouds.rows || changed || icons_changed {
            self.browser.clouds.rows = rows;
            cx.notify();
        }
    }

    pub(crate) fn refresh_clouds(&mut self, manual: bool, cx: &mut Context<Self>) {
        let Some(catalog) = cx.try_global::<Catalog>() else {
            return;
        };
        if catalog.scanning {
            if manual {
                self.show_file_message(tr("正在读取").into(), cx);
            }
            return;
        }
        cx.global_mut::<Catalog>().scanning = true;
        let api = self.browser.platform.clone();
        cx.spawn(async move |weak, cx| {
            if !manual {
                gpui::Timer::after(Duration::from_millis(320)).await;
            }
            let icons_api = api.clone();
            let result = cx
                .background_executor()
                .spawn(async move { api.cloud_roots() })
                .await;
            let targets = result.as_ref().ok().cloned().unwrap_or_default();
            let _ = cx.update(|cx| {
                let catalog = cx.global_mut::<Catalog>();
                catalog.scanning = false;
                catalog.failed = result.is_err();
                if let Ok(roots) = result {
                    catalog.replace(roots);
                    catalog.icons.clear();
                }
                if manual {
                    let _ = weak.update(cx, |ws, cx| {
                        if ws.privacy.active() {
                            return;
                        }
                        let c = cx.global::<Catalog>();
                        let text = if c.failed {
                            "无法读取系统云盘, 可手动添加文件夹"
                        } else if c.roots.is_empty() {
                            "未发现系统云盘, 可手动添加文件夹"
                        } else {
                            "云盘已刷新"
                        };
                        if c.failed {
                            ws.show_file_error(tr(text).into(), cx);
                        } else {
                            ws.show_file_message(tr(text).into(), cx);
                        }
                    });
                }
            });
            if !targets.is_empty() {
                let (roots, icons) = cx
                    .background_executor()
                    .spawn(async move {
                        let icons = root_icons(icons_api.as_ref(), &targets);
                        (targets, icons)
                    })
                    .await;
                let _ = cx.update(|cx| {
                    if cx.global::<Catalog>().roots == roots {
                        cx.global_mut::<Catalog>().icons = icons;
                    }
                });
            }
        })
        .detach();
    }

    pub(crate) fn cloud_path(&self, path: &Path) -> bool {
        self.browser
            .clouds
            .rows
            .iter()
            .any(|r| within(path, &r.path))
            || self
                .browser
                .clouds
                .registered
                .iter()
                .any(|root| within(path, root))
    }

    pub(crate) fn open_cloud(
        &mut self,
        row: Row,
        explorer: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.privacy.active()
            || self.browser.clouds.busy
            || !self.browser.clouds.rows.contains(&row)
        {
            return;
        }
        let pane = self.active;
        let tab = self.pane(pane).tab();
        let (serial, from) = (tab.id, tab.path().to_owned());
        let api = self.browser.platform.clone();
        let query = row.clone();
        self.browser.clouds.busy = true;
        cx.notify();
        cx.spawn_in(w, async move |weak, cx| {
            let valid = cx
                .background_executor()
                .spawn(async move {
                    if let Some(id) = &query.registration
                        && !api.cloud_roots().is_ok_and(|roots| {
                            roots
                                .iter()
                                .any(|r| r.registration == *id && same(&r.path, &query.path))
                        })
                    {
                        return false;
                    }
                    api.cloud_identity(&query.path)
                        .is_ok_and(|id| query.bookmark.as_ref().is_none_or(|b| b.identity == id))
                })
                .await;
            let _ = weak.update_in(cx, |ws, w, cx| {
                ws.browser.clouds.busy = false;
                cx.notify();
                let tab = ws.pane(pane).tab();
                if ws.privacy.active()
                    || ws.active != pane
                    || tab.id != serial
                    || tab.path() != from
                    || tab.navigation.pending().is_some()
                    || !ws.browser.clouds.rows.contains(&row)
                {
                    return;
                }
                if !valid {
                    let failed = &mut ws.browser.clouds.failed;
                    if !failed.contains(&row.path) {
                        if failed.len() >= 192 {
                            failed.remove(0);
                        }
                        failed.push(row.path);
                    }
                    ws.sync_clouds(w, cx);
                    ws.shell_menu_feedback(tr("云盘暂不可用或位置已变化, 请检查客户端后重试"), cx);
                    ws.refresh_clouds(false, cx);
                    return;
                }
                ws.browser.clouds.failed.retain(|p| !same(p, &row.path));
                ws.sync_clouds(w, cx);
                if row.offline {
                    ws.refresh_clouds(false, cx);
                }
                if explorer {
                    let api = ws.browser.platform.clone();
                    cx.spawn(async move |weak, cx| {
                        if cx
                            .background_executor()
                            .spawn(async move { api.explore_directory(&row.path) })
                            .await
                            .is_err()
                        {
                            let _ = weak.update(cx, |ws, cx| {
                                ws.shell_menu_feedback(tr("无法打开文件夹"), cx)
                            });
                        }
                    })
                    .detach();
                } else {
                    ws.navigate(pane, row.path, w, cx);
                }
            });
        })
        .detach();
    }
}
