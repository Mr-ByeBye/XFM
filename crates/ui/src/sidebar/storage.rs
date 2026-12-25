use super::*;
use std::path::Path;

fn replaces_mount(offline: bool, group_hidden: bool, item_hidden: bool) -> bool {
    !offline && !group_hidden && !item_hidden
}

pub(super) fn visible_cloud(ws: &Workspace, path: &Path) -> bool {
    ws.browser.clouds.rows.iter().any(|row| {
        crate::window::cloud::same(&row.path, path)
            && replaces_mount(
                row.offline,
                ws.sidebar_hidden("cloud"),
                ws.item_hidden("cloud", &row.path),
            )
    })
}

// 和网络位置页使用相同的已发现挂载点, 渲染侧边栏时不探测网络
pub(crate) fn network_mounts(ws: &Workspace) -> impl Iterator<Item = &Path> {
    let saved = &ws.desktop.network_locations;
    saved.iter().map(PathBuf::as_path).chain(
        ws.browser
            .places
            .iter()
            .filter(|place| {
                place.drive_kind == Some(xfm_platform::DriveKind::Network)
                    && !saved
                        .iter()
                        .any(|p| crate::window::cloud::same(p, &place.path))
                    && !visible_cloud(ws, &place.path)
            })
            .map(|place| place.path.as_path()),
    )
}

pub(super) fn render_connections(
    ws: &Workspace,
    columns: usize,
    tips: bool,
    cx: &Context<Workspace>,
) -> Div {
    let tab = ws.pane(ws.active).tab();
    let active = tab.network.sidebar_connection();
    let mut rows = layout::grid(columns);
    for profile in &ws.desktop.bucket_profiles {
        let key = format!("connection:{}", profile.id);
        if ws.sidebar_hidden(&key) {
            continue;
        }
        let id = profile.id.clone();
        let tint = if profile.r2 {
            ws.palette.archive
        } else if profile.file_service && profile.bucket != "SFTP" {
            ws.palette.image
        } else {
            ws.palette.code
        };
        let tip = profile.label.clone();
        rows = rows.child(layout::cell(
            columns,
            location_with_icon(
                icon("cloud")
                    .monochrome(true)
                    .size(px(16.))
                    .text_color(tint),
                profile.label.clone(),
                active == Some(profile.id.as_str()),
                ws.palette,
            )
            .when(columns > 1, layout::compact)
            .id(gpui::SharedString::from(key))
            .when(tips, |d| {
                d.tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
            })
            .on_click(cx.listener(move |ws, event: &gpui::ClickEvent, w, cx| {
                if event.click_count() == 1 {
                    ws.open_sidebar_connection(&id, w, cx);
                }
            })),
        ));
    }
    for path in network_mounts(ws) {
        if ws.item_hidden("share", path) {
            continue;
        }
        let target = path.to_owned();
        let full = path.display().to_string();
        let item = location_row("disk", full.clone(), tab.path() == path, ws.palette)
            .when(columns > 1, layout::compact)
            .id(gpui::SharedString::from(sidebar_key("share", path)))
            .when(tips && (!cfg!(windows) || path.parent().is_some()), |row| {
                // 盘符本身完整可见, 额外的悬浮提示会覆盖磁盘右键菜单
                row.tooltip(move |w, cx| Tooltip::new(full.clone()).build(w, cx))
            })
            .on_click(
                cx.listener(move |ws, _, w, cx| ws.navigate(ws.active, target.clone(), w, cx)),
            );
        #[cfg(windows)]
        let item = {
            let root = path.to_owned();
            item.on_mouse_down(
                gpui::MouseButton::Right,
                cx.listener(move |ws, event, w, cx| {
                    ws.sidebar_drive_menu(&root, event, w, cx);
                }),
            )
        };
        rows = rows.child(layout::cell(columns, item));
    }
    rows
}

#[test]
fn only_visible_online_cloud_replaces_mount() {
    assert!(replaces_mount(false, false, false));
    assert!(!replaces_mount(true, false, false));
    assert!(!replaces_mount(false, true, false));
    assert!(!replaces_mount(false, false, true));
}
