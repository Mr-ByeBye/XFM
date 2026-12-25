use super::*;
use crate::display::Display;
use xfm_core::tr;

#[derive(Clone, Debug, PartialEq, gpui::Action)]
#[action(namespace=xfm,no_json)]
pub(super) struct Arrange {
    group: bool,
    key: Option<SortKey>,
}
pub(super) fn sorts(group: bool) -> MenuItem {
    use SortKey::*;
    let mut items = Vec::new();
    if group {
        items.push(MenuItem::action(tr("不分组"), Arrange { group, key: None }));
    }
    for k in [
        Name, Kind, Modified, Created, Size, Extension, Accessed, Attributes,
    ] {
        if group && matches!(k, Extension | Accessed | Attributes) {
            continue;
        }
        items.push(MenuItem::action(
            file_list::column_label(k),
            Arrange {
                group,
                key: Some(k),
            },
        ));
    }
    MenuItem::submenu(Menu {
        name: tr(if group {
            "分组依据"
        } else {
            "排序依据"
        })
        .into(),
        items,
    })
}
pub(super) fn displays() -> MenuItem {
    use Display::*;
    use commands::views::*;
    MenuItem::submenu(Menu {
        name: tr("显示").into(),
        items: vec![
            MenuItem::action(Details.item().1, ViewDetails),
            MenuItem::action(List.item().1, ViewList),
            MenuItem::action(Small.item().1, ViewSmall),
            MenuItem::action(Medium.item().1, ViewMedium),
            MenuItem::action(Large.item().1, ViewLarge),
            MenuItem::action(Tiles.item().1, ViewTiles),
            MenuItem::action(Thumbnails.item().1, ViewThumbnails),
            MenuItem::action(Preview.item().1, ViewPreview),
            MenuItem::action(Photos.item().1, ViewPhotos),
        ],
    })
}
impl Workspace {
    #[cfg(not(target_os = "macos"))]
    pub(super) fn build_menu(w: &mut Window, cx: &mut Context<Self>) -> Entity<AppMenuBar> {
        let owner = cx.weak_entity();
        let bar = AppMenuBar::new(w, cx);
        bar.update(cx, |bar, _| {
            bar.set_action_state(move |a, cx| {
                owner
                    .upgrade()
                    .map_or((false, false), |v| v.read(cx).menu_state(a))
            })
        });
        bar
    }
    pub(super) fn arrange(&mut self, a: &Arrange, w: &mut Window, cx: &mut Context<Self>) {
        if !self.menu_state(a).0 {
            return;
        }
        let id = self.file_target();
        if a.group {
            self.activate_pane(id, w, cx);
            self.panes[id.index()].tab_mut().sort.extra.group = a.key;
            self.store_directory_view(id, None);
            self.remember(w);
            self.sort_changed(id, w, cx)
        } else if let Some(key) = a.key {
            self.sort_by(id, key, w, cx)
        }
    }
    pub(crate) fn menu_state(&self, a: &dyn gpui::Action) -> (bool, bool) {
        use commands::views::*;
        let a = a.as_any();
        let pane = self.pane(self.active);
        let tab = pane.tab();
        let id = self.file_target();
        let target = self.pane(id).tab();
        let normal = !target.virtual_location();
        let ready = normal && target.navigation.pending().is_none() && target.visible().is_some();
        if let Some(v) = a.downcast_ref::<Arrange>() {
            return if v.group {
                (
                    ready && target.display.details() && !target.columns_active(),
                    target.sort.extra.group == v.key,
                )
            } else {
                (ready, v.key.is_some_and(|k| target.sort.rank(k).is_some()))
            };
        }
        let file = |cmd| self.can_file_command(id, cmd, None);
        macro_rules! flag {
            ($action:ty,$enabled:expr $(,$checked:expr)?) => {
                if a.is::<$action>() {
                    return ($enabled, flag!(@checked $($checked)?))
                }
            };
            (@checked) => { false };
            (@checked $v:expr) => { $v };
        }
        flag!(UndoFile, self.operations.can_replay(false));
        flag!(RedoFile, self.operations.can_replay(true));
        #[cfg(windows)]
        if target.computer() {
            flag!(
                OpenSelection,
                target.selected_drive.is_some()
                    || target.selected_portable.is_some()
                    || target.device().is_some_and(|page| page.can_copy())
            );
        }
        flag!(OpenSelection, ready && target.selection_count() > 0);
        flag!(CreateFolder, file(FileCommand::Create(true)));
        flag!(CreateFile, file(FileCommand::Create(false)));
        flag!(RenameItem, file(FileCommand::Rename));
        flag!(ManageFileTags, !self.desktop.quick_tools.disable_tags);
        flag!(FindTab, true);
        flag!(AdvancedSearch, true);
        flag!(FeatureGuide, true);
        flag!(BatchRename, file(FileCommand::BatchRename));
        flag!(CutItems, file(FileCommand::Cut));
        flag!(CopyItems, file(FileCommand::Copy));
        #[cfg(target_os = "macos")]
        flag!(PasteMoveItems, self.can_paste_move(id));
        flag!(PasteItems, file(FileCommand::Paste));
        flag!(CopyOtherPane, file(FileCommand::CopyOther));
        flag!(MoveOtherPane, file(FileCommand::MoveOther));
        flag!(DeleteSelected, file(FileCommand::Delete(None)));
        flag!(CloseDirectoryTab, pane.tabs.len() > 1 && !tab.locked);
        flag!(NextDirectoryTab, pane.tabs.len() > 1);
        flag!(PreviousDirectoryTab, pane.tabs.len() > 1);
        flag!(NavigateBack, tab.can_step(false));
        flag!(NavigateForward, tab.can_step(true));
        flag!(NavigateUp, tab.can_go_up());
        flag!(SwitchPane, self.dual);
        flag!(NewWorkspace, self.can_save_workspace());
        flag!(ManageWorkspaces, !self.privacy.active());
        flag!(ToggleDual, true, self.dual);
        flag!(HorizontalTabs, true, !self.desktop.view.vertical_tabs);
        flag!(VerticalTabs, true, self.desktop.view.vertical_tabs);
        flag!(
            LinkBrowse,
            self.linked_browsing() || self.pair_ready(),
            self.linked_browsing()
        );
        flag!(
            ToggleCompare,
            self.current_compare() || self.pair_ready(),
            self.current_compare()
        );
        flag!(CompareDeep, self.pair_ready());
        flag!(CompareHash, self.pair_ready());
        flag!(CompareQuick, self.pair_ready());
        flag!(SelectDiff, self.current_compare() && !self.comparing());
        flag!(ClearDiff, self.current_compare());
        flag!(ToggleSidebar, true, self.sidebar_visible);
        flag!(
            TogglePreviewPane,
            true,
            self.toolbar_settings.preview_pane.visible
        );
        flag!(ToggleHidden, normal, target.sort.show_hidden);
        flag!(ColumnBrowser, tab.can_columns(), tab.columns_active());
        if let Some(b) = &target.bin {
            flag!(SelectAll, b.has_items());
            flag!(FileDetails, b.has_items() && b.selected() == 1);
            flag!(FocusSearch, true);
            flag!(FocusFilter, true);
        }
        #[cfg(windows)]
        if target.computer() {
            flag!(FileDetails, target.selected_drive.is_some());
            flag!(AnalyzeSpace, target.selected_drive.is_some());
        }
        if target.analysis.is_some() {
            flag!(FocusSearch, true);
            flag!(FocusFilter, true);
            flag!(FocusAddress, false);
        }
        flag!(FileDetails, ready);
        flag!(
            AnalyzeSpace,
            ready
                && (target.selection_count() == 0
                    || target.selection.single_path().is_some_and(|p| target
                        .visible()
                        .is_some_and(|l| l
                            .row_for(p)
                            .and_then(|i| l.entry(i))
                            .is_some_and(|e| e.kind == xfm_core::Kind::Directory && !e.symlink))))
        );
        flag!(
            FileChecksum,
            ready
                && target.selection_count() > 0
                && target.visible().is_some_and(|l| l.order.iter().all(|i| {
                    let e = l.by_index(*i);
                    e.kind == xfm_core::Kind::File || !target.visible_selection().contains(&e.path)
                }))
        );
        flag!(
            EditZip,
            ready
                && target.selection_count() == 1
                && target
                    .selection
                    .paths()
                    .next()
                    .is_some_and(|p| p.extension().is_some_and(|s| s.eq_ignore_ascii_case("zip")))
        );
        flag!(
            SelectAll,
            ready && target.visible().is_some_and(|list| !list.order.is_empty())
        );
        flag!(AddToCollection, ready && target.selection_count() > 0);
        flag!(FocusSearch, normal);
        flag!(FocusFilter, normal);
        flag!(OpenConsole, normal);
        let display = tab.analysis.is_none()
            && !xfm_core::is_bin(tab.path())
            && self.active != PaneId::Results;
        flag!(
            ViewDetails,
            display,
            !tab.columns_active() && tab.display.preset() == Display::Details
        );
        flag!(
            ViewList,
            display,
            !tab.columns_active() && tab.display.preset() == Display::List
        );
        flag!(
            ViewSmall,
            display,
            !tab.columns_active() && tab.display.preset() == Display::Small
        );
        flag!(
            ViewMedium,
            display,
            !tab.columns_active() && tab.display.preset() == Display::Medium
        );
        flag!(
            ViewLarge,
            display,
            !tab.columns_active() && tab.display.preset() == Display::Large
        );
        flag!(
            ViewTiles,
            display,
            !tab.columns_active() && tab.display.preset() == Display::Tiles
        );
        flag!(
            ViewThumbnails,
            display,
            !tab.columns_active() && tab.display.preset() == Display::Thumbnails
        );
        flag!(
            ViewPreview,
            display,
            !tab.columns_active() && tab.display.preset() == Display::Preview
        );
        flag!(
            ViewPhotos,
            display && self.photos_available(self.active),
            !tab.columns_active() && tab.display.preset() == Display::Photos
        );
        (true, false)
    }
}
