use super::*;
use gpui_component::input::Input;
use xfm_core::tr;
use xfm_platform::menu_label_key as key;

#[cfg(target_os = "macos")]
use crate::context_menu::layout;
#[cfg(windows)]
use crate::context_menu::windows::layout;
mod editor;
mod plan;
#[cfg(windows)]
mod samples;
#[derive(Default)]
pub(super) struct Catalog {
    labels: Vec<String>,
    loading: bool,
    #[cfg(windows)]
    pub(super) decision: Option<String>,
    #[cfg(windows)]
    pub(super) detail: Option<String>,
    #[cfg(windows)]
    mixed_parents: bool,
    #[cfg(windows)]
    submenus: std::collections::HashSet<String>,
    #[cfg(target_os = "macos")]
    applications: Option<gpui::Task<()>>,
    failed: bool,
    sample: String,
    editor: editor::Editor,
}

impl Catalog {
    pub(super) fn reset_selection(&mut self) {
        self.editor.at = None;
        self.editor.origin = plan::Origin::All;
    }
    pub(super) fn search_changed(&mut self) {
        self.editor
            .source_scroll
            .scroll_to_item(0, gpui::ScrollStrategy::Top);
        self.editor.at = None;
        self.editor.revision = self.editor.revision.wrapping_add(1);
    }
}

impl Settings {
    #[cfg(target_os = "macos")]
    pub(super) fn load_catalog(&mut self, cx: &mut Context<Self>) {
        use plan::Scope;
        use xfm_core::Kind;
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        cx.notify();
        let ws = owner.read(cx);
        let tab = ws.pane(ws.active).tab();
        let scope = self.catalog.editor.scope;
        let list = tab.visible();
        let selected = tab.selection.paths().next().and_then(|path| {
            let list = list?;
            list.entry(list.row_for(path)?)
        });
        let kind = match scope {
            Scope::All | Scope::Current => match selected {
                Some(entry) if entry.kind == Kind::Directory => Scope::Folder,
                Some(_) => Scope::File,
                None => Scope::Blank,
            },
            other => other,
        };
        self.catalog.applications = None;
        self.catalog.loading = false;
        self.catalog.reset_selection();
        self.catalog.search_changed();
        self.catalog.editor.kind = kind;
        self.catalog.editor.multi =
            matches!(scope, Scope::All | Scope::Current) && tab.selection.len() > 1;
        let native = ws.macos_settings.native_menu && ws.active != PaneId::Results;
        self.catalog.labels = if native && scope == Scope::All {
            ws.mac_app_labels.clone()
        } else {
            Vec::new()
        };
        self.catalog.sample = if native { "macOS" } else { "XFM" }.into();
        // 仅在编辑菜单时采样一个本地文件, 不扫描目录, 不从设置读取应用路径
        if !native
            || kind != Scope::File
            || self.catalog.editor.multi
            || tab.virtual_location()
            || ws.privacy.active()
        {
            return;
        }
        let sample = selected
            .filter(|entry| entry.kind == Kind::File)
            .or_else(|| {
                if scope != Scope::File {
                    return None;
                }
                list?
                    .directory
                    .entries
                    .iter()
                    .take(128)
                    .find(|entry| entry.kind == Kind::File && !entry.symlink)
            });
        let Some(sample) = sample.filter(|entry| {
            !entry.symlink
                && crate::browser::drive_for(&ws.browser.places, &entry.path)
                    != Some(xfm_platform::DriveKind::Network)
        }) else {
            if scope == Scope::File {
                self.catalog.sample = tr("请先在文件列表中选择一个文件").into();
            }
            return;
        };
        let path = sample.path.clone();
        self.catalog.sample = path
            .file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy()
            .into_owned();
        let platform = ws.browser.platform.clone();
        self.catalog.loading = true;
        let job = cx.background_spawn(async move {
            let mut apps = platform.mac_open_with_apps(&path);
            apps.sort_unstable();
            apps.chunk_by(|a, b| a.0 == b.0)
                .filter(|chunk| chunk.len() == 1)
                .take(128)
                .map(|chunk| chunk[0].0.clone())
                .collect::<Vec<_>>()
        });
        self.catalog.applications = Some(cx.spawn(async move |weak, cx| {
            let labels = job.await;
            let _ = weak.update(cx, |this, cx| {
                this.catalog.loading = false;
                this.catalog.labels = labels;
                this.catalog.search_changed();
                cx.notify();
            });
        }));
    }

    fn transfer(
        &mut self,
        hidden: bool,
        label: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        #[cfg(windows)]
        let label = xfm_platform::archive_template(&label).map_or(label, str::to_owned);
        let mut saved = owner.read(cx).hidden_native_menu_items.clone();
        let name = key(&label);
        if name.is_empty() {
            return;
        }
        saved.retain(|item| {
            key(item) != name && (!cfg!(windows) || key(item) != key(&format!("XFM - {label}")))
        });
        if !hidden {
            saved.push(label);
        }
        self.apply(Change::HiddenNativeMenuItems(saved), window, cx);
    }

    pub(super) fn menu_controls(&self, p: Palette, cx: &Context<Self>) -> Div {
        let Some(owner) = self.owner.upgrade() else {
            return div();
        };
        let choices = [None, Some(false), Some(true)];
        let view = &owner.read(cx).desktop.view;
        let current = if view.hide_menu_icons {
            Some(choices.len())
        } else {
            choices
                .iter()
                .position(|choice| *choice == view.menu_color_icons)
        };
        div()
            .child(setting_row(
                tr("右键菜单图标"),
                tr("仅影响文件和文件夹的右键菜单"),
                p,
                RadioGroup::horizontal("menu-icon-style")
                    .children(
                        [tr("跟随外观"), tr("线框"), tr("彩色"), tr("无图标")]
                            .map(|name| Radio::new(name).small().label(name)),
                    )
                    .selected_index(current)
                    .on_click(cx.listener(move |this, index, w, cx| {
                        if *index == choices.len() {
                            this.apply(Change::HideMenuIcons, w, cx);
                        } else if let Some(&choice) = choices.get(*index) {
                            this.apply(Change::MenuIconStyle(choice), w, cx);
                        }
                    })),
            ))
            .child(divider(p))
            .child(self.edit_layout(p, cx))
    }
}
