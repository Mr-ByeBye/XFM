use super::*;
use gpui_component::input::Input;
use xfm_core::tr;
use xfm_platform::menu_label_key as key;

#[cfg(target_os = "macos")]
use crate::context_menu::layout;
#[cfg(windows)]
use crate::context_menu::windows::layout;
mod editor;
pub(super) mod groups;
mod history;
mod plan;
#[cfg(windows)]
mod programs;
#[cfg(target_os = "macos")]
#[path = "menu/mac_programs.rs"]
mod programs;
#[cfg(windows)]
mod samples;
#[cfg(windows)]
mod studio;
mod toolbar;
pub(super) use history::Layout;
use plan::Scope;
// Button::icon 会把 SVG 当作单色蒙版. 设置工具沿用外观图标, 菜单样例独立按右键图标设置绘制
fn button_label(glyph: &'static str, title: impl Into<gpui::SharedString>) -> Div {
    div()
        .flex()
        .items_center()
        .gap_1()
        .whitespace_nowrap()
        .line_height(gpui::relative(1.))
        .child(icon(glyph).size(px(14.)))
        .child(title.into())
}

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
    #[cfg(target_os = "macos")]
    services: Option<gpui::Task<()>>,
    failed: bool,
    sample: String,
    editor: editor::Editor,
    group_edit: Option<String>,
    local_choices: bool,
    opened: std::collections::HashSet<String>,
    #[cfg(target_os = "macos")]
    extension: String,
    programs: programs::State,
    #[cfg(windows)]
    pub(super) studio: studio::State,
    apps_tab: bool,
    history: std::cell::RefCell<history::History>,
    #[cfg(target_os = "macos")]
    mac_app_selected: Option<u64>,
}

impl Catalog {
    fn scope(&self) -> Scope {
        #[cfg(windows)]
        {
            self.studio.scope
        }
        #[cfg(target_os = "macos")]
        {
            self.editor.scope
        }
    }

    fn set_scope(&mut self, scope: Scope) {
        #[cfg(windows)]
        {
            self.studio.scope = scope;
        }
        #[cfg(target_os = "macos")]
        {
            self.editor.scope = scope;
        }
    }

    // 全部和当前选区读取目录, Windows 的文件类型页使用隔离样例
    pub(super) fn uses_catalog(&self) -> bool {
        !self.apps_tab
            && (cfg!(target_os = "macos") || matches!(self.scope(), Scope::All | Scope::Current))
    }

    pub(super) fn reset_selection(&mut self) {
        self.editor.at = None;
        self.editor.origin = plan::Origin::All;
    }
    pub(super) fn search_changed(&mut self) {
        #[cfg(windows)]
        self.studio.reset_source_scroll();
        self.editor
            .source_scroll
            .scroll_to_item(0, gpui::ScrollStrategy::Top);
        self.editor.at = None;
        self.editor.revision = self.editor.revision.wrapping_add(1);
    }
}

// 只在应用目录写入成功后同步清理引用, 避免复用旧编号时继承之前的隐藏或分组规则
fn prune_app_layout(
    order: &mut Vec<String>,
    groups: &mut std::collections::BTreeMap<String, String>,
    hides: &mut xfm_core::MenuHides,
    commands: &[xfm_core::menu_apps::Command],
) {
    let keep =
        |id: &str| layout::program_id(id).is_none_or(|n| commands.iter().any(|cmd| cmd.id == n));
    order.retain(|k| keep(k));
    groups.retain(|k, _| keep(k));
    hides.retain(|_, items| {
        items.retain(|k, _| keep(k));
        !items.is_empty()
    });
}

impl Settings {
    fn remove_command_button(
        &self,
        id: u64,
        index: usize,
        p: Palette,
        cx: &Context<Self>,
    ) -> Button {
        let confirm = self.catalog.programs.remove == Some(id);
        Button::new(("remove-app-command", index))
            .xsmall()
            .ghost()
            .text_color(p.error)
            .when(confirm, |b| b.label(tr("确认移除")))
            .when(!confirm, |b| {
                b.compact()
                    .w_5()
                    .child(crate::icons::icon("trash").size(px(13.)))
            })
            .tooltip(tr("仅移除 XFM 中的命令, 不删除应用"))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.program_update(id, programs::Update::Delete, cx)
            }))
    }

    #[cfg(target_os = "macos")]
    pub(super) fn load_catalog(&mut self, cx: &mut Context<Self>) {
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
        self.catalog.labels = if scope == Scope::All {
            ws.mac_app_labels.clone()
        } else {
            Vec::new()
        };
        self.catalog.extension.clear();
        self.catalog.sample = "macOS".into();
        self.catalog.services = None;
        if !ws.privacy.active() {
            let api = ws.browser.platform.clone();
            let target = owner.downgrade();
            self.catalog.services = Some(cx.spawn(async move |weak, cx| {
                let list = cx
                    .background_spawn(async move { api.mac_file_services() })
                    .await;
                let _ = target.update(cx, |ws, _| {
                    ws.mac_file_services = list.into_iter().collect()
                });
                let _ = weak.update(cx, |this, cx| {
                    this.catalog.search_changed();
                    cx.notify();
                });
            }));
        }
        // 仅在编辑菜单时采样一个本地文件, 不扫描目录, 不从设置读取应用路径
        if kind != Scope::File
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
        self.catalog.extension = path
            .extension()
            .and_then(|x| x.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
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
                .map(|chunk| chunk[0].clone())
                .collect::<Vec<_>>()
        });
        self.catalog.applications = Some(cx.spawn(async move |weak, cx| {
            let apps = job.await;
            let labels = apps.iter().map(|(name, _)| name.clone()).collect();
            let _ = owner.update(cx, |ws, _| ws.mac_app_paths = apps.into_iter().collect());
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

    fn menu_busy(&self) -> bool {
        #[cfg(windows)]
        {
            self.catalog.programs.busy() || self.catalog.programs.editing()
        }
        #[cfg(target_os = "macos")]
        {
            self.mac_program_pending()
        }
    }

    pub(in crate::settings) fn studio_tab(&mut self, i: usize, cx: &mut Context<Self>) {
        if self.menu_busy() {
            return;
        }
        self.catalog.apps_tab = i == 1;
        self.catalog.group_edit = None;
        self.catalog.programs.remove = None;
        #[cfg(windows)]
        self.catalog.studio.clear_tools();
        if self.catalog.uses_catalog() {
            self.load_catalog(cx);
        }
        cx.notify()
    }

    fn menu_tabs(&self, current: usize, narrow: bool, p: Palette, cx: &Context<Self>) -> Div {
        let locked = self.menu_busy();
        let tab = |index, title: &'static str| {
            let active = current == index;
            div()
                .flex()
                .items_center()
                .min_w_0()
                .id(("menu-page", index))
                .h_full()
                .flex_shrink_0()
                .px(px(if narrow { 3. } else { 12. }))
                .border_b_2()
                .border_color(if active {
                    p.accent
                } else {
                    gpui::transparent_black()
                })
                .text_color(if active { p.accent } else { p.text })
                .text_size(px(if narrow { 12. } else { 13. }))
                .whitespace_nowrap()
                .when(active, |d| d.font_weight(FontWeight::SEMIBOLD))
                .when(locked && !active, |d| d.text_color(p.muted))
                .when(!locked && !active, |d| {
                    d.cursor_pointer().hover(move |d| d.bg(p.hover))
                })
                .child(tr(title))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !active && !locked {
                        this.studio_tab(index, cx)
                    }
                }))
        };
        div()
            .flex()
            .items_center()
            .min_w_0()
            .h(px(37.))
            .flex_shrink_0()
            .gap(px(1.))
            .px(px(if narrow { 2. } else { 6. }))
            .border_b_1()
            .border_color(p.border)
            .child(tab(0, "菜单布局"))
            .child(tab(1, "应用管理"))
    }
    pub(super) fn menu_controls(&self, p: Palette, window: &Window, cx: &Context<Self>) -> Div {
        let Some(owner) = self.owner.upgrade() else {
            return div();
        };
        let ws = owner.read(cx);
        let narrow = window.viewport_size().width
            - Category::nav_width(window)
            - theme::SETTINGS_PADDING * 2.
            < px(700.);
        let tabs = div().flex().flex_col().flex_grow().flex_shrink_0().child(
            self.menu_tabs(usize::from(self.catalog.apps_tab), narrow, p, cx)
                .bg(p.canvas),
        );
        #[cfg(windows)]
        if self.catalog.programs.editing() {
            return tabs.child(self.program_controls(ws, p, cx));
        }
        if self.catalog.apps_tab {
            #[cfg(windows)]
            return tabs.child(self.studio_body(ws, p, window.viewport_size().height, cx));
            #[cfg(target_os = "macos")]
            return tabs.child(self.program_controls(ws, p, cx));
        }
        let tabs = tabs
            .child(self.menu_icons(p, cx))
            .child(divider(p))
            .child(self.layout_toolbar(ws, narrow, p, cx));
        #[cfg(windows)]
        if !self.catalog.uses_catalog() {
            return tabs.child(self.studio_body(ws, p, window.viewport_size().height, cx));
        }
        let error = if ws.menu_programs.is_err() {
            Some("应用配置无法读取, 已保留原文件")
        } else if ws.session_writer.is_none() {
            Some("当前会话只读, 请在主实例中设置系统集成")
        } else {
            self.catalog.programs.error()
        };
        tabs.when_some(error, |d, e| {
            d.child(div().px(theme::INSET).text_color(p.error).child(tr(e)))
        })
        .child(self.edit_layout(p, cx))
    }
    fn menu_icons(&self, p: Palette, cx: &Context<Self>) -> Div {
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
        div().flex_shrink_0().child(setting_row(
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
    }
}

#[cfg(test)]
mod cleanup_tests {
    use super::*;
    #[test]
    fn scope_changes_share_one_layout_and_apps_never_load_the_catalog() {
        let mut catalog = Catalog::default();
        for scope in Scope::VALUES {
            catalog.set_scope(scope);
            assert_eq!(catalog.scope(), scope);
            assert_eq!(
                catalog.uses_catalog(),
                cfg!(target_os = "macos") || matches!(scope, Scope::All | Scope::Current)
            );
            catalog.apps_tab = true;
            assert!(!catalog.uses_catalog());
            catalog.apps_tab = false;
        }
    }
    #[test]
    fn removing_disabled_app_clears_only_its_layout_and_rules() {
        let mut other = xfm_core::menu_apps::Command::custom("other".into());
        other.id = 14;
        let mut order = ["open", "group:Tools", "app:11", "app:14", "|", "copy"]
            .map(String::from)
            .to_vec();
        let mut groups = std::collections::BTreeMap::from([
            ("app:11".into(), "Tools".into()),
            ("copy".into(), "Tools".into()),
        ]);
        let mut hidden = xfm_core::MenuHides::from([
            ("zip".into(), [("app:11".into(), "A".into())].into()),
            (
                "*".into(),
                [
                    ("app:11".into(), "A".into()),
                    ("app:14".into(), "B".into()),
                    ("choice:a".into(), "A".into()),
                ]
                .into(),
            ),
        ]);
        prune_app_layout(&mut order, &mut groups, &mut hidden, &[other]);
        assert_eq!(order, ["open", "group:Tools", "app:14", "|", "copy"]);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups["copy"], "Tools");
        assert!(!hidden.contains_key("zip"));
        assert!(!hidden["*"].contains_key("app:11"));
        assert!(hidden["*"].contains_key("app:14"));
        assert!(hidden["*"].contains_key("choice:a"));
    }
}
