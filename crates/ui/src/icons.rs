pub(crate) mod file;

use std::{
    borrow::Cow,
    collections::{HashMap, VecDeque},
    rc::Rc,
    sync::Arc,
};

use gpui::{
    App, AppContext, AssetSource, Context, IntoElement, RenderImage, Result, SharedString, Styled,
    Window, px,
};
use gpui_component::Icon;
use xfm_platform::FileIconKind;

use crate::window::Workspace;

pub struct XfmAssets;

// 不同路径使 GPUI 分别缓存原色图和可染色的线框蒙版
macro_rules! color_assets {
    ($($name:literal),+ $(,)?) => {
        const COLORS: &[(&str, &str, &[u8])] = &[$((
            $name, concat!("xfm/color/",$name,".svg"),
            include_bytes!(concat!("../../../assets/icons/color/",$name,".svg"))
        )),+];
    }
}
// 按名称排序, 文件列表绘制时使用二分查找
color_assets!(
    "address",
    "application",
    "archive",
    "back",
    "batch-rename",
    "book",
    "cache",
    "camera",
    "captions",
    "check",
    "chevron",
    "close",
    "cloud",
    "code",
    "collection",
    "columns",
    "compare-panes",
    "copy",
    "dashboard",
    "database",
    "desktop",
    "disc",
    "disk",
    "disk-image",
    "document",
    "down",
    "download",
    "dual",
    "file",
    "file-link",
    "filter",
    "folder",
    "folder-new",
    "folder-path",
    "folder-path-lock",
    "font",
    "forward",
    "git-branch",
    "grip",
    "hidden",
    "hidden-off",
    "history",
    "home",
    "image",
    "info",
    "installer",
    "keyboard",
    "library",
    "link",
    "link-browse",
    "list",
    "lock",
    "menu-color",
    "menu-complete",
    "menu-cut",
    "menu-mac",
    "menu-more",
    "menu-share",
    "menu-submenu",
    "menu-warning",
    "menu-windows",
    "moon",
    "move",
    "paste",
    "pdf",
    "playlist",
    "plus",
    "preview-music",
    "preview-pane",
    "preview-pause",
    "preview-play",
    "preview-video",
    "preview-volume",
    "pushpin",
    "pushpin-blue",
    "refresh",
    "rename",
    "search",
    "settings",
    "sheet",
    "sidebar",
    "sidebar-right",
    "single",
    "slides",
    "space-free",
    "space-used",
    "stacked",
    "star",
    "sun",
    "swap",
    "tab-groups",
    "tab-left",
    "tab-list",
    "tab-right",
    "tablet",
    "tag",
    "terminal",
    "text",
    "theme",
    "trash",
    "tree",
    "unlock",
    "up",
    "update-alert",
    "view-details",
    "view-large",
    "view-list",
    "view-medium",
    "view-preview",
    "view-small",
    "view-tiles",
    "window-maximize",
    "window-minimize",
    "window-restore",
    "workspace-new"
);

struct ColorIcons(bool);
impl gpui::Global for ColorIcons {}

pub(crate) fn color_enabled(cx: &App) -> bool {
    cx.try_global::<ColorIcons>().is_some_and(|style| style.0)
}

pub(crate) fn set_color_icons(value: bool, cx: &mut App) {
    if cx
        .try_global::<ColorIcons>()
        .is_none_or(|current| current.0 != value)
    {
        cx.set_global(ColorIcons(value));
        cx.refresh_windows();
    }
}

// XFM 原型自绘线图标,使用一致的 24x24 网格和笔画.
const ICONS: &[(&str, &str)] = &[
    (
        "cache",
        "M3 6a8 3 0 1 0 16 0 8 3 0 1 0-16 0M3 6v11c0 1.6 3 3 7 3M19 6v4M3 11c0 1.6 3 3 7 3M22 17a5 5 0 1 1-10 0 5 5 0 0 1 10 0M17 14v3l2 1",
    ),
    (
        "cloud",
        "M7 19a5 5 0 1 1 0-10 6.5 6.5 0 0 1 12.5 2A4.2 4.2 0 0 1 18 19z",
    ),
    (
        "menu-cut",
        "M9 6.5a3.5 3.5 0 1 1-7 0 3.5 3.5 0 1 1 7 0M9 17.5a3.5 3.5 0 1 1-7 0 3.5 3.5 0 1 1 7 0M8 9l13 11M8 15L21 4",
    ),
    ("menu-color", "M3 20l4-1L20 6l-3-3L4 16zM14 6l3 3M12 21h9"),
    ("menu-share", "M12 15V3m-4 4 4-4 4 4M7 10H4v11h16V10h-3"),
    ("menu-submenu", "M3 5h17M3 12h9M3 19h9M17 9l4 4-4 4"),
    ("menu-more", "M3 12h2m6 0h2m6 0h2"),
    (
        "menu-complete",
        "M4 3h16a1 1 0 0 1 1 1v16a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1zM3 8h18M7 12h1m3 0h6M7 16h1m3 0h6",
    ),
    (
        "menu-mac",
        "M9 9H6a3 3 0 1 1 3-3v12a3 3 0 1 1-3-3h12a3 3 0 1 1-3 3V6a3 3 0 1 1 3 3H9z",
    ),
    ("menu-windows", "M3 4l18-2v20L3 20zM11 3v18M3 12h18"),
    (
        "disc",
        "M12 2a10 10 0 1 1 0 20 10 10 0 0 1 0-20zm0 7a3 3 0 1 1 0 6 3 3 0 0 1 0-6zM5 11q1-5 6-6m8 8q-1 5-6 6",
    ),
    (
        "disk-image",
        "M4 2h16v20H4zM12 5a5 5 0 1 1 0 10 5 5 0 0 1 0-10zm0 5h.1M8 19h8",
    ),
    (
        "camera",
        "M2 7h5l2-3h6l2 3h5v13H2zM12 9a4 4 0 1 1 0 8 4 4 0 0 1 0-8z",
    ),
    (
        "playlist",
        "M3 5h10M3 10h7M3 15h5m8 3V6l5-1v4l-5 1m0 8a3 3 0 1 1-6 0 3 3 0 1 1 6 0",
    ),
    ("captions", "M2 4h20v16H2zM5 12h9m3 0h2M5 16h4m3 0h7"),
    (
        "pdf",
        "M5 2h10l4 4v16H5zM8 18q6-12 4-12-2 0 0 5 4 7 5 4 0-2-7 0l-2 3",
    ),
    (
        "book",
        "M5 19V5q0-3 3-3h11v16H8q-5 0-2 4h13M13 2v9l2-2 2 2V2",
    ),
    ("document", "M4 2h11l5 5v15H4zM8 10h8m-8 4h8m-8 4h5"),
    ("sheet", "M4 2h11l5 5v15H4zM8 10h8v8H8zM8 14h8M12 10v8"),
    (
        "slides",
        "M2 4h20v14H2zM12 18v4m-4 0h8M11 7a4 4 0 1 0 4 4h-4z",
    ),
    ("text", "M5 2h10l4 4v16H5zM8 10h8m-4 0v8m-2 0h4"),
    ("font", "M3 3h18v18H3zM7 17l5-11 5 11m-8-3h6"),
    (
        "installer",
        "M2 7l10-5 10 5v10l-10 5-10-5zM2 7l10 5 10-5m-10 5v10M7 4.5l10 5v4",
    ),
    (
        "library",
        "M2 5h20v14H2zM6 3v2m6-2v2m6-2v2M6 19v2m6-2v2m6-2v2M9 9l-3 3 3 3m6-6 3 3-3 3",
    ),
    (
        "database",
        "M3 6a9 4 0 1 0 18 0 9 4 0 1 0-18 0zm0 0v12a9 4 0 1 0 18 0V6M3 12a9 4 0 1 0 18 0",
    ),
    ("file-link", "M5 10V2h14v20H5M3 19q0-7 9-7M9 8l5 4-5 4"),
    ("terminal", "M3 4h18v16H3zM7 9l3 3-3 3m6 0h4"),
    (
        "menu-warning",
        "M10.4 4a1.85 1.85 0 0 1 3.2 0l8 14a1.85 1.85 0 0 1-1.6 2.8H4A1.85 1.85 0 0 1 2.4 18zM12 9v5m0 3h.01",
    ),
    ("history", "M3 11a9 9 0 1 1 2 7M3 5v6h6m3-4v6h6"),
    ("view-list", "M4 5h16M4 10h16M4 15h16M4 20h16"),
    (
        "view-small",
        "M3 4h3v3H3zM10 4h3v3h-3zM17 4h3v3h-3zM3 11h3v3H3zM10 11h3v3h-3zM17 11h3v3h-3zM3 18h3v3H3zM10 18h3v3h-3zM17 18h3v3h-3z",
    ),
    (
        "view-medium",
        "M2 5h4v5H2zM10 5h4v5h-4zM18 5h4v5h-4zM2 14h4v5H2zM10 14h4v5h-4zM18 14h4v5h-4z",
    ),
    (
        "view-large",
        "M3 3h7v7H3zM14 3h7v7h-7zM3 14h7v7H3zM14 14h7v7h-7z",
    ),
    (
        "view-tiles",
        "M3 4h6v6H3zM13 5h8m-8 4h5M3 14h6v6H3zM13 15h8m-8 4h5",
    ),
    (
        "view-details",
        "M3 4h18v16H3zM3 9h18M3 14h18M12 9v11m5-11v11",
    ),
    (
        "preview-pane",
        "M7 19H4q-2 0-2-2V5q0-2 2-2h14q2 0 2 2v3M2 7h14M18.5 14a5 5 0 1 1-10 0 5 5 0 1 1 10 0zM17 17.5l5 4.5",
    ),
    (
        "view-preview",
        "M3 4h8v7H3zM3 14h8v6H3zM14 5h7m-7 4h5m-5 6h7m-7 4h5",
    ),
    ("pushpin", "M8 3h8m-7 0v6l-4 5h14l-4-5V3m-3 11v7"),
    ("back", "M19 12H5m7-7-7 7 7 7"),
    ("forward", "M5 12h14m-7-7 7 7-7 7"),
    ("swap", "M3 8h18l-5-5M21 16H3l5 5"),
    ("up", "M12 19V5m-7 7 7-7 7 7"),
    ("refresh", "M20 11a8 8 0 1 0-2 6m2-11v5h-5"),
    ("search", "M17 10a7 7 0 1 1-14 0 7 7 0 0 1 14 0M15 15l6 6"),
    ("filter", "M3 5h18l-7 8v5l-4 2v-7z"),
    (
        "hidden-off",
        "M3 3l18 18M9 6.5q1.5-.5 3-.5 6 0 10 6-1 1.7-3 3.4M6 7.8Q3.7 9.5 2 12q4 6 10 6 2.7 0 4.4-1.1M9.7 9.7a3.25 3.25 0 0 0 4.6 4.6",
    ),
    (
        "hidden",
        "M2 12s4-6 10-6 10 6 10 6-4 6-10 6S2 12 2 12zm12 0a2 2 0 1 0-4 0 2 2 0 0 0 4 0z",
    ),
    (
        "link",
        "M10 7l2-2a4 4 0 0 1 6 6l-2 2m-2 4-2 2a4 4 0 0 1-6-6l2-2m1 4 6-6",
    ),
    ("plus", "M12 5v14M5 12h14"),
    ("close", "m6 6 12 12M18 6 6 18"),
    ("lock", "M6 10h12v10H6zM8 10V7a4 4 0 0 1 8 0v3m-4 4v2"),
    ("unlock", "M4 10h12v10H4zM13 10V7a4 4 0 0 1 8 0M10 14v2"),
    ("window-minimize", "M5 12h14"),
    ("window-maximize", "M5 5h14v14H5z"),
    ("window-restore", "M5 8h11v11H5zM8 8V5h11v11h-3"),
    ("chevron", "m9 5 7 7-7 7"),
    (
        "tab-groups",
        "M2 7l10-5 10 5-10 5zM2 12l10 5 10-5M2 17l10 5 10-5",
    ),
    ("tab-left", "m15 5-7 7 7 7"),
    (
        "tree",
        "M2 2h4l1.5 1.5H13V9H2zM6 9v11h7M6 13h7m0-3h3l1.5 1.5H22V15h-9zM13 17h3l1.5 1.5H22v3.5h-9z",
    ),
    (
        "columns",
        "M2 4h20v16H2zM9 4v16m6-16v16M4.5 8h2m-2 4h2m5-2h1m5 4h2",
    ),
    ("down", "m6 9 6 6 6-6"),
    (
        "git-branch",
        "M6 8v8m0-2c0-4 12 0 12-6M3 5a3 3 0 1 0 6 0a3 3 0 1 0-6 0M3 19a3 3 0 1 0 6 0a3 3 0 1 0-6 0M15 5a3 3 0 1 0 6 0a3 3 0 1 0-6 0",
    ),
    ("check", "m5 12 4 4L19 6"),
    (
        "folder",
        "M3 6a1 1 0 0 1 1-1h5l2 2h9a1 1 0 0 1 1 1v10a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1z",
    ),
    (
        "folder-path",
        "M2 6Q2 4 4 4H9L12 7H20Q22 7 22 9V18Q22 20 20 20H4Q2 20 2 18ZM10 10 7 13 10 16M7 13H15Q17 13 17 16",
    ),
    (
        "folder-path-lock",
        "M8 20H4Q2 20 2 18V6Q2 4 4 4H9L12 7H13M11 14H22V22H11ZM13.5 14V11a3 3 0 0 1 6 0v3M16.5 17V19",
    ),
    (
        "folder-new",
        "M3 6a1 1 0 0 1 1-1h5l2 2h9a1 1 0 0 1 1 1v10a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1zM12 10v6m-3-3h6",
    ),
    ("disk", "m5 5-2 9v4h18v-4l-2-9zM3 14h18m-4 2h1"),
    (
        "tablet",
        "M6 2h12a2 2 0 0 1 2 2v16a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2zM10 18.5h4",
    ),
    (
        "star",
        "m12 3 2.8 5.7 6.2.9-4.5 4.4 1 6.2-5.5-3-5.5 3 1-6.2L3 9.6l6.2-.9z",
    ),
    ("download", "M12 3v12m-5-5 5 5 5-5M4 16v4h16v-4"),
    ("file", "M6 3h8l4 4v14H6zm8 0v5h4M9 12h6m-6 4h6"),
    ("image", "M3 5h18v14H3zm0 11 5-5 4 4 3-3 6 5m-5-8h.1"),
    ("archive", "M5 9v12h14V9M3 4h18v5H3zm7 9h4"),
    ("code", "m8 6-6 6 6 6m8-12 6 6-6 6M14 4l-4 16"),
    ("collection", "M3 12h5l2 3h4l2-3h5v8H3zM5 9V5h14v4M8 2h8"),
    ("copy", "M8 8h12v12H8zm8-4H4v12"),
    ("paste", "M9 5H5v15h14V5h-4m-6-2h6v4H9zm0 9h6m-6 4h6"),
    (
        "batch-rename",
        "M3 5h12M3 10h8M3 15h4M3 20h3m3 0 1-4L19 7l3 3-9 9-4 1Zm8-11 3 3",
    ),
    ("rename", "M4 18v2h2L20 6l-2-2L4 18Zm11-11 2 2M9 20h11"),
    ("move", "M3 6h6l2 2h3m-1 11H4V6m10 8h8m-4-4 4 4-4 4"),
    ("trash", "M4 6h16M9 6V3h6v3M6 6l1 14h10l1-14M10 10v6m4-6v6"),
    ("sidebar", "M3 5h18v14H3zm6 0v14"),
    ("sidebar-right", "M3 5h18v14H3zm12 0v14"),
    ("list", "M4 6h1m3 0h12M4 12h1m3 0h12M4 18h1m3 0h12"),
    (
        "keyboard",
        "M2 5h20v14H2zM5 9h1m3 0h1m3 0h1m3 0h1M5 12h1m3 0h1m3 0h1m3 0h1M8 15h8",
    ),
    ("single", "M3 5h18v14H3z"),
    ("dual", "M3 5h18v14H3zm9 0v14"),
    (
        "dashboard",
        "M3 3h7v10H3zM14 3h7v5h-7zM3 17h7v4H3zM14 12h7v9h-7z",
    ),
    (
        "link-browse",
        "M2 19V5h7v14H2Zm13 0V5h7v14h-7ZM6 12h12M4 12l2-2m-2 2 2 2m14-2-2-2m2 2-2 2",
    ),
    (
        "space-free",
        "M10 3a9 9 0 1 0 11 11H10zM14 3v7h7a8 8 0 0 0-7-7zM16 6l2 2",
    ),
    (
        "space-used",
        "M10 3a9 9 0 1 0 11 11H10zM14 3v7h7a8 8 0 0 0-7-7zM7.5 7v9m-2-6v4m4 2.5v2m2.5-2h4",
    ),
    ("stacked", "M3 5h18v14H3zm0 7h18"),
    (
        "compare-panes",
        "M9 7h12m-4-4 4 4-4 4M15 17H3m4-4-4 4 4 4M3 5v4m18 6v4",
    ),
    (
        "workspace-new",
        "M11 19H3V4h18v7M3 8h18M9 8v11M14 17.5h8M18 13.5v8",
    ),
    ("theme", "M12 3a9 9 0 1 0 0 18zm0 0a9 9 0 0 1 0 18"),
    (
        "sun",
        "M12 8a4 4 0 1 0 0 8 4 4 0 0 0 0-8zm0-5v2m0 14v2M3 12h2m14 0h2M5.6 5.6 7 7m10 10 1.4 1.4M18.4 5.6 17 7M7 17l-1.4 1.4",
    ),
    (
        "moon",
        "M20.8 14.1A9 9 0 1 1 9.9 3.2 7.5 7.5 0 0 0 20.8 14.1Z",
    ),
    (
        "settings",
        "M4 6h4m4 0h8M4 12h9m4 0h3M4 18h3m4 0h9M8 4v4h4V4zM13 10v4h4v-4zM7 16v4h4v-4z",
    ),
    (
        "tag",
        "M3 4h9l9 9-8 8-10-10zM7 8a1 1 0 1 0 2 0 1 1 0 1 0-2 0",
    ),
    (
        "update-alert",
        "M12 2a10 10 0 1 0 0 20 10 10 0 0 0 0-20zm0 5v6m0 4h.01",
    ),
    ("grip", "M8 5h1m6 0h1M8 12h1m6 0h1M8 19h1m6 0h1"),
    ("info", "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18zm0 8v5m0-8h.01"),
    (
        "preview-video",
        "M3 5h18v14H3zM7 5v14m10-14v14M3 10h4m10 0h4M3 14h4m10 0h4m-10-4 3 2-3 2z",
    ),
    (
        "preview-music",
        "M9 17V6l11-3v12M9 10l11-3M9 17a3 2.5 0 1 1-6 0 3 2.5 0 1 1 6 0m11-2a3 2.5 0 1 1-6 0 3 2.5 0 1 1 6 0",
    ),
    ("preview-play", "M7 4l12 8-12 8z"),
    ("preview-pause", "M8 5v14m8-14v14"),
    (
        "preview-volume",
        "M4 9h4l5-4v14l-5-4H4zM16 9q3 3 0 6M19 6q6 6 0 12",
    ),
    ("address", "M4 7h16v10H4zm3 5h.1m3 0h7"),
];

// 组首双箭头以蒙版复用组色, 避免每帧绘制路径
pub(crate) const LINE_GRIP: &str = "xfm/line-grip.svg";
const LINE_GRIP_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><path fill="none" stroke="black" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" d="M7 3.5 2.5 8 7 12.5M13.5 3.5 9 8l4.5 4.5"/></svg>"#;

impl AssetSource for XfmAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if path == LINE_GRIP {
            return Ok(Some(Cow::Borrowed(LINE_GRIP_SVG)));
        }
        if path.starts_with("xfm/color/") {
            return Ok(COLORS
                .iter()
                .find(|(_, key, _)| *key == path)
                .map(|(_, _, bytes)| Cow::Borrowed(*bytes)));
        }
        let name = match path {
            // 组件库的菜单和通知使用固定路径
            "icons/close.svg" => "close",
            "icons/info.svg" => "info",
            "icons/chevron-down.svg" => "down",
            "icons/chevron-right.svg" => "chevron",
            "icons/check.svg" => "check",
            path => {
                let Some(name) = path
                    .strip_prefix("xfm/")
                    .and_then(|path| path.strip_suffix(".svg"))
                else {
                    return Ok(None);
                };
                name
            }
        };
        Ok(ICONS.iter().find(|(id, _)| *id == name).map(|(_, data)| {
            Cow::Owned(format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><path d="{data}" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/></svg>"#
            ).into_bytes())
        }))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        Ok(if path.trim_end_matches('/') == "xfm/color" {
            COLORS.iter().map(|(_, path, _)| (*path).into()).collect()
        } else if path.trim_end_matches('/') == "xfm" {
            ICONS
                .iter()
                .map(|(name, _)| format!("xfm/{name}.svg").into())
                .chain(std::iter::once(LINE_GRIP.into()))
                .collect()
        } else {
            Vec::new()
        })
    }
}

pub(crate) fn pin_symbol(pinned: bool) -> &'static str {
    if pinned { "pushpin" } else { "pushpin-blue" }
}

pub fn line_icon(name: &str) -> Icon {
    if name == "move-down" {
        return line_icon("up").rotate(gpui::percentage(0.5));
    }
    let name = match name {
        "pushpin-blue" => "pushpin",
        "tab-list" => "down",
        "tab-right" => "chevron",
        "home" => "star",
        "desktop" | "application" => "single",
        _ => name,
    };
    Icon::default()
        .path(format!("xfm/{name}.svg"))
        .size(px(15.))
}

#[derive(IntoElement)]
pub(crate) struct Glyph {
    name: &'static str,
    style: gpui::StyleRefinement,
    tint: Option<gpui::Hsla>,
    color_override: Option<bool>,
}

pub fn icon(name: &'static str) -> Glyph {
    Glyph {
        name,
        style: Default::default(),
        tint: None,
        color_override: None,
    }
    .size(px(15.))
    .flex_shrink_0()
}

impl Glyph {
    pub fn monochrome(mut self, value: bool) -> Self {
        self.color_override = value.then_some(false);
        self
    }

    pub(crate) fn colored(mut self, value: bool) -> Self {
        self.color_override = Some(value);
        self
    }
}

impl Styled for Glyph {
    fn style(&mut self) -> &mut gpui::StyleRefinement {
        &mut self.style
    }
    fn text_color(mut self, color: impl Into<gpui::Hsla>) -> Self {
        self.tint = Some(color.into());
        self
    }
}

impl gpui::RenderOnce for Glyph {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let color_name = if self.name == "move-down" {
            "down"
        } else {
            self.name
        };
        if self.color_override.unwrap_or_else(|| color_enabled(cx))
            && let Ok(i) = COLORS.binary_search_by_key(&color_name, |(name, _, _)| *name)
        {
            // img 保留 SVG 原色, 按固定资源名复用 GPUI 图片缓存
            let mut image = gpui::img(COLORS[i].1);
            *image.style() = self.style;
            return image.into_any_element();
        }
        let mut line = line_icon(self.name);
        *line.style() = self.style;
        if let Some(tint) = self.tint {
            line = line.text_color(tint)
        }
        line.into_any_element()
    }
}

#[derive(Default)]
pub struct ShellIcons {
    entries: HashMap<Rc<FileIconKind>, Option<Arc<RenderImage>>>,
    order: VecDeque<Rc<FileIconKind>>,
    bytes: usize,
    loading: bool,
    #[cfg(target_os = "macos")]
    menu_requests: std::cell::RefCell<Vec<FileIconKind>>,
}

#[cfg(windows)]
pub(crate) fn program_key(path: &std::path::Path) -> FileIconKind {
    FileIconKind::Program(path.to_owned())
}
#[cfg(target_os = "macos")]
pub(crate) fn menu_image(
    owner: gpui::WeakEntity<Workspace>,
    path: std::path::PathBuf,
) -> gpui::ImageSource {
    // 仅渲染到屏幕的菜单行请求图标. 同帧去重并复用文件列表的限量缓存和后台加载
    let key = FileIconKind::Path(path);
    gpui::ImageSource::from(move |w: &mut gpui::Window, cx: &mut gpui::App| {
        let view = owner.upgrade()?;
        let cache = &view.read(cx).shell_icons;
        if let Some(v) = cache.entries.get(&key) {
            return v.clone().map(Ok);
        }
        let mut pending = cache.menu_requests.borrow_mut();
        if pending.len() >= 64 || pending.contains(&key) {
            return None;
        }
        pending.push(key.clone());
        if pending.len() != 1 {
            return None;
        }
        drop(pending);
        let weak = owner.clone();
        w.defer(cx, move |window, cx| {
            let _ = weak.update(cx, |ws, cx| {
                let keys = ws.shell_icons.menu_requests.take();
                ws.load_shell_icons(keys, window, cx);
            });
        });
        None
    })
}
impl ShellIcons {
    #[cfg(windows)]
    pub(crate) fn missing_programs(
        &self,
        keys: impl Iterator<Item = FileIconKind>,
    ) -> Vec<FileIconKind> {
        if self.loading {
            return Vec::new();
        }
        let mut missing = Vec::new();
        for key in keys {
            if !self.entries.contains_key(&key) && !missing.contains(&key) {
                missing.push(key);
                if missing.len() == 8 {
                    break;
                }
            }
        }
        missing
    }
    // 4K 下同屏的小图标可能多于 512 个. 同时限制像素和键数, 避免后排挤出首排后每帧重取.
    const ITEMS: usize = 4096;
    const BYTES: usize = 32 * 1024 * 1024;

    // 相邻缩放级别共用缓存, 小尺寸时降低请求分辨率, 控制整屏像素量.
    pub(crate) fn pixels(mode: crate::display::Display) -> u32 {
        match mode.icon_size() as u16 {
            0..=24 => 32,
            25..=64 => 64,
            65..=88 => 96,
            89..=136 => 128,
            137..=160 => 160,
            _ => 192,
        }
    }

    fn push(
        &mut self,
        key: FileIconKind,
        image: Option<Arc<RenderImage>>,
        mut release: impl FnMut(Arc<RenderImage>),
    ) {
        let size = |img: &RenderImage| img.as_bytes(0).map_or(0, <[u8]>::len);
        let std::collections::hash_map::Entry::Vacant(slot) = self.entries.entry(Rc::new(key))
        else {
            return;
        };
        self.order.push_back(slot.key().clone());
        self.bytes += image.as_deref().map_or(0, size);
        slot.insert(image);
        while self.entries.len() > Self::ITEMS || self.bytes > Self::BYTES {
            let Some(key) = self.order.pop_front() else {
                break;
            };
            if let Some(Some(old)) = self.entries.remove(&key) {
                self.bytes -= size(&old);
                release(old);
            }
        }
    }

    pub fn get(&self, kind: &FileIconKind) -> Option<Arc<RenderImage>> {
        self.entries.get(kind)?.clone()
    }
}

impl Workspace {
    pub fn load_shell_icons(
        &mut self,
        keys: Vec<FileIconKind>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.shell_icons.loading {
            return;
        }
        let mut missing = Vec::new();
        let mut paths = 0;
        for key in keys {
            if !self.shell_icons.entries.contains_key(&key) && !missing.contains(&key) {
                if matches!(key, FileIconKind::Preview { .. }) {
                    paths += 1;
                }
                missing.push(key);
            }
            // 工作量按实际要访问的路径计数, 即使第一项是通用文件夹图标.
            if paths >= 8 || missing.len() == 64 {
                break;
            }
        }
        if missing.is_empty() {
            return;
        }
        self.shell_icons.loading = true;
        let platform = self.browser.platform.clone();
        #[cfg(windows)]
        let thumbnails = self.thumbnails.clone();
        let load = cx.background_spawn(async move {
            missing
                .into_iter()
                .map(|key| {
                    #[cfg(windows)]
                    let pixels = thumbnails.list_image(&key);
                    #[cfg(not(windows))]
                    let pixels: Option<image::RgbaImage> = None;
                    let icon = pixels
                        .or_else(|| {
                            let icon = file::native(platform.as_ref(), &key)?;
                            image::RgbaImage::from_raw(icon.size, icon.size, icon.bgra)
                        })
                        .map(|pixels| Arc::new(RenderImage::new([image::Frame::new(pixels)])));
                    (key, icon)
                })
                .collect::<Vec<_>>()
        });
        cx.spawn_in(window, async move |weak, cx| {
            let batch = load.await;
            let _ = weak.update_in(cx, |this, window, cx| {
                let cache = &mut this.shell_icons;
                cache.loading = false;
                #[cfg(target_os = "macos")]
                window.refresh();
                for (key, image) in batch {
                    cache.push(key, image, |old| {
                        let _ = window.drop_image(old);
                    });
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod color_icon_tests {
    use super::*;

    #[test]
    fn popup_submenu_has_a_right_arrow() {
        assert!(XfmAssets.load("icons/chevron-right.svg").unwrap().is_some());
    }

    #[test]
    fn larger_thumbnail_entries_share_the_previous_pixel_budget() {
        let mut icons = ShellIcons::default();
        let image = Arc::new(RenderImage::new([image::Frame::new(
            image::RgbaImage::new(192, 192),
        )]));
        let mut dropped = 0;
        let key = |n: usize| FileIconKind::File(Some(n.to_string().into()));
        for n in 0..300 {
            icons.push(key(n), Some(image.clone()), |_| dropped += 1);
        }
        let capacity = (32 * 1024 * 1024) / (192 * 192 * 4);
        assert_eq!(icons.entries.len(), capacity);
        assert_eq!(dropped, 300 - capacity);
        assert_eq!(icons.bytes, capacity * 192 * 192 * 4);
        for n in 300..300 + ShellIcons::ITEMS {
            icons.push(key(n), None, |_| dropped += 1);
        }
        assert_eq!(icons.entries.len(), ShellIcons::ITEMS);
        assert_eq!(icons.order.len(), ShellIcons::ITEMS);
        assert_eq!(icons.bytes, 0);
        assert_eq!(dropped, 300);
    }

    #[test]
    fn dense_small_icons_stay_cached_after_a_full_visible_batch() {
        let mut icons = ShellIcons::default();
        let image = Arc::new(RenderImage::new([image::Frame::new(
            image::RgbaImage::new(32, 32),
        )]));
        let key = |n| FileIconKind::Preview {
            path: format!("{n}.exe").into(),
            modified: None,
            bytes: None,
            pixels: 32,
            image: xfm_platform::PreviewImage::SystemIcon,
        };
        for n in 0..2048 {
            icons.push(key(n), Some(image.clone()), |_| unreachable!());
        }
        assert!(icons.get(&key(0)).is_some());
        assert!(icons.get(&key(2047)).is_some());
        assert_eq!(icons.bytes, 8 * 1024 * 1024);
    }

    #[test]
    fn all_thumbnail_buckets_fit_the_4k_pixel_budget() {
        for size in [12, 28, 68, 100, 160, 192] {
            let mode = crate::display::Display::Thumbnails.at_size(size);
            let grid = mode.grid(3840.);
            // 每档中尺寸最小的项密度最高. 还要容纳半露的行和虚拟列表测量行.
            let count = grid.cols * ((2160. / f32::from(grid.height)).ceil() as usize + 2);
            let pixels = ShellIcons::pixels(mode) as usize;
            assert!(count <= ShellIcons::ITEMS);
            assert!(count * pixels * pixels * 4 <= ShellIcons::BYTES);
        }
    }

    #[test]
    fn artwork_is_sorted_embedded_and_visible() {
        assert!(COLORS.windows(2).all(|pair| pair[0].0 < pair[1].0));
        for &(name, path, _) in COLORS {
            let data = XfmAssets.load(path).unwrap().unwrap();
            let tree = resvg::usvg::Tree::from_data(&data, &Default::default()).unwrap();
            let mut pixels = resvg::tiny_skia::Pixmap::new(15, 15).unwrap();
            let scale = 15. / tree.size().width();
            resvg::render(
                &tree,
                resvg::tiny_skia::Transform::from_scale(scale, scale),
                &mut pixels.as_mut(),
            );
            assert!(
                pixels
                    .pixels()
                    .iter()
                    .any(|p| p.alpha() > 100 && p.red() != p.blue()),
                "{name}"
            );
        }
    }
    #[test]
    fn line_grip_is_a_small_reusable_mask() {
        let data = XfmAssets.load(LINE_GRIP).unwrap().unwrap();
        let tree = resvg::usvg::Tree::from_data(&data, &Default::default()).unwrap();
        assert_eq!((tree.size().width(), tree.size().height()), (16., 16.));
        let mut pixels = resvg::tiny_skia::Pixmap::new(32, 32).unwrap();
        resvg::render(
            &tree,
            resvg::tiny_skia::Transform::from_scale(2., 2.),
            &mut pixels.as_mut(),
        );
        for x in [5, 18] {
            assert!(pixels.pixel(x, 16).unwrap().alpha() > 200);
            assert!(pixels.pixel(x + 6, 16).unwrap().alpha() < 80);
        }
    }

    #[test]
    fn every_action_has_a_color_icon() {
        for &(name, _) in ICONS {
            assert!(COLORS.iter().any(|asset| asset.0 == name), "{name}");
        }
    }
}
