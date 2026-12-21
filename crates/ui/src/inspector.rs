use crate::{
    icons::icon,
    operations::dialog_drag::DialogDrag,
    theme::{self, Palette},
    window::{PaneId, Workspace},
};
use gpui::{prelude::*, *};
use gpui_component::{
    Disableable, Sizable, WindowExt,
    button::{Button, ButtonVariants},
    input::{Input, InputEvent, InputState},
    tooltip::Tooltip,
};
use std::{
    io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use xfm_core::{format_size, tr};
use xfm_filesystem::inspect;
use xfm_platform::Platform;
pub(crate) mod analysis;
mod checks;
pub(crate) mod columns;
mod properties;

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Tool {
    FileDetails,
    AnalyzeSpace,
    FileChecksum,
    BrowseTrash,
    ColumnBrowser,
    EditZip,
}
use Tool::*;

impl Workspace {
    pub(crate) fn show_inspector(
        &mut self,
        tool: Tool,
        paths: Option<Vec<PathBuf>>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if w.has_active_dialog(cx) || self.privacy.active() {
            return;
        }
        if tool == BrowseTrash {
            self.open_place(true, w, cx);
            return;
        }
        if tool == ColumnBrowser {
            self.toggle_columns(self.active, w, cx);
            return;
        }
        let pane = self.file_target();
        let tab = self.pane(pane).tab();
        if tab.bin.is_some() && tool == FileDetails {
            self.bin_details(pane, w, cx);
            return;
        }
        let mut paths = match paths {
            Some(items) => items,
            None => {
                #[cfg(windows)]
                if tab.computer()
                    && let Some(root) = tab.selected_drive.clone()
                {
                    return self.show_inspector(tool, Some(vec![root]), w, cx);
                }
                if tab.virtual_location() {
                    return;
                }
                tab.selection.paths().map(ToOwned::to_owned).collect()
            }
        };
        if tool == EditZip {
            self.edit_zip(pane, &paths, w, cx);
            return;
        }
        if paths.is_empty() {
            if tool == FileChecksum {
                return;
            }
            paths.push(tab.path().to_path_buf());
        }
        if tool == AnalyzeSpace {
            if paths.len() == 1 {
                self.open_usage(paths.remove(0), w, cx)
            }
            return;
        }
        let count = paths.len();
        if tool == FileChecksum && count > 1 {
            let view = checks::create(
                self.browser.platform.clone(),
                Arc::new(paths),
                cx.weak_entity(),
                w,
                cx,
            );
            let drag = DialogDrag::named("checksum-report", true, cx);
            w.open_dialog(cx, move |d, w, _| {
                let height = 309. + f32::from(checks::list_height(count, w));
                drag.standard(d, w, tr("批量校验"), 730., height)
                    .overlay_closable(false)
                    .child(view.clone())
            });
            return;
        }
        let view = properties::create(
            self.browser.platform.clone(),
            paths,
            tool == FileChecksum,
            w,
            cx,
        );
        w.open_dialog(cx, move |d, w, cx| {
            let props = view.read(cx);
            let size = props.dialog_size(w);
            let d = d
                .close_button(!props.applying())
                .keyboard(!props.applying());
            props
                .drag
                .standard(
                    d.p_0(),
                    w,
                    tr("属性"),
                    size.width.into(),
                    size.height.into(),
                )
                .overlay_closable(false)
                .child(view.clone())
        });
    }
}

fn palette(cx: &App) -> Palette {
    Palette::new(gpui_component::Theme::global(cx).is_dark())
}
fn button(id: impl Into<ElementId>, label: &'static str) -> Button {
    Button::new(id).small().compact().label(tr(label))
}
fn close_button() -> Button {
    Button::new("dismiss")
        .small()
        .w(px(70.))
        .label(tr("关闭"))
        .primary()
        .on_click(|_, w, cx| w.close_dialog(cx))
}
fn basename(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}
fn copy(text: String, cx: &mut App) {
    cx.write_to_clipboard(ClipboardItem::new_string(text))
}
fn meter(value: f32, p: Palette) -> Div {
    div()
        .w_full()
        .h(px(5.))
        .flex_none()
        .rounded_sm()
        .bg(p.line)
        .child(
            div()
                .h_full()
                .rounded_sm()
                .w(relative(value.clamp(0., 1.)))
                .bg(p.accent),
        )
}
fn details_count(t: inspect::Totals) -> String {
    format!(
        "{} {}  /  {} {}",
        t.files,
        tr("个文件"),
        t.directories,
        tr("个文件夹")
    )
}
fn skipped(t: inspect::Totals) -> String {
    let mut parts = Vec::new();
    if t.denied > 0 {
        parts.push(format!("{} {}", tr("无权限"), t.denied))
    }
    if t.skipped > 0 {
        parts.push(format!("{} {}", tr("未计入"), t.skipped))
    }
    parts.join("  /  ")
}

fn date(v: Option<std::time::SystemTime>) -> String {
    v.and_then(crate::file_list::modified_text)
        .unwrap_or_else(|| "-".into())
}
