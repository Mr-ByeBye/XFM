use gpui::{App, Div, KeyBinding, Stateful, actions, prelude::*};

use crate::window::Workspace;

mod palette;
pub(crate) use palette::phonetic_keys;
pub(crate) mod shortcuts;
pub(crate) mod views;

actions!(
    xfm,
    [
        QuitXfm,
        OpenSettings,
        OpenAbout,
        CommandPalette,
        FileDetails,
        AnalyzeSpace,
        FindDuplicates,
        DissolveFolders,
        FileChecksum,
        BrowseTrash,
        BrowseComputer,
        ColumnBrowser,
        EditZip,
        NewDirectoryTab,
        CloseDirectoryTab,
        NextDirectoryTab,
        PreviousDirectoryTab,
        ToggleSidebar,
        TogglePreviewPane,
        ToggleDual,
        HorizontalTabs,
        VerticalTabs,
        LinkBrowse,
        ToggleCompare,
        CompareQuick,
        CompareDeep,
        CompareHash,
        SelectDiff,
        ClearDiff,
        NewWorkspace,
        ManageWorkspaces,
        LightAppearance,
        DarkAppearance,
        SystemAppearance,
        FocusAddress,
        DuplicateWindow,
        FitColumns,
        ZoomWindow,
        NavigateBack,
        NavigateForward,
        NavigateUp,
        RefreshDirectory,
        ToggleHidden,
        SwitchPane,
        OpenConsole,
        ToggleTools,
        ToggleCollection,
        AddToCollection,
        FocusSearch,
        FocusFilter,
        CloseFilter,
        CreateFolder,
        CreateFile,
        RenameItem,
        ManageFileTags,
        FindTab,
        AdvancedSearch,
        FeatureGuide,
        BatchRename,
        CancelInlineRename,
        CancelFileDrag,
        UndoFile,
        RedoFile,
        FileHistory,
        CopyItems,
        CutItems,
        MoveOtherPane,
        PasteItems,
        PasteMoveItems,
        CopyOtherPane,
        SelectAll,
        ClearSelection,
        OpenSelection,
        ListLeft,
        OpenDirectorySelection,
        RowUp,
        RowDown,
        RowFirst,
        RowLast,
        RowPageUp,
        RowPageDown,
        ExtendUp,
        ExtendDown,
        ExtendFirst,
        ExtendLast,
        ExtendPageUp,
        ExtendPageDown
    ]
);

actions!(
    xfm,
    [DeleteSelected, PermanentDelete, FastDelete, RecycleSelected]
);

actions!(xfm, [QuickPreview, AlternatePreview]);
#[cfg(windows)]
actions!(
    xfm,
    [
        ListContextMenu,
        ExtendedListMenu,
        ExpandSelectionTree,
        SelectionDetails,
        CycleFocus
    ]
);

#[cfg(windows)]
macro_rules! tab_numbers {
    ($($name:ident => $number:literal),*)=>{
        actions!(xfm,[$($name),*]);
        fn tab_keys()->Vec<KeyBinding>{vec![$(KeyBinding::new(if $number==2 {""}else{concat!("ctrl-",$number)},$name,NAVIGATION)),*]}
        fn attach_tab_keys(root:Stateful<Div>,cx:&mut gpui::Context<Workspace>)->Stateful<Div>{
            root$(.on_action(cx.listener(|this,_:&$name,w,cx|{
                let id=this.active;
                if this.pane(id).tabs.len()>=$number{this.switch_tab(id,$number-1,w,cx)}
            })))*
        }
    }
}
#[cfg(windows)]
tab_numbers!(TabNumber1=>1,TabNumber2=>2,TabNumber3=>3,TabNumber4=>4,TabNumber5=>5,TabNumber6=>6,TabNumber7=>7,TabNumber8=>8,TabNumber9=>9);

const APPLICATION: Option<&str> = Some("Xfm && !XfmTerminal");
// 单行重命名框的 Input 也绑定了查找. 让这里的搜索命令与其同层,
// 保留普通文本编辑器及预览内自己的查找行为.
const SEARCH_CONTEXT: Option<&str> =
    Some("(Xfm && !XfmTerminal) || (XfmRename > Input) || (XfmFilter > Input)");
const LIST: Option<&str> = Some("XfmFileList");
const PREVIEW: Option<&str> = Some("XfmFileList || XfmStation");
const PREVIEW_KEY: &str = "space";
const ALTERNATE_PREVIEW_KEY: &str = "shift-space";
const NAVIGATION: Option<&str> = Some("Xfm && !Input && !XfmTerminal");
pub const FILTER: &str = "XfmFilter";

#[derive(Clone, Copy)]
pub enum RowMotion {
    Up,
    Down,
    First,
    Last,
    PageUp,
    PageDown,
}

pub fn bind(cx: &mut App, windows_style: bool) {
    cx.bind_keys(default_bindings(windows_style));
}

fn default_bindings(windows_style: bool) -> Vec<KeyBinding> {
    let windows_style = windows_style || cfg!(windows);
    let command = if windows_style { "ctrl" } else { "cmd" };
    use KeyBinding as Key;
    let mut bindings = vec![
        Key::new(
            if cfg!(target_os = "macos") {
                "cmd-,"
            } else {
                "ctrl-,"
            },
            OpenSettings,
            if cfg!(windows) { APPLICATION } else { None },
        ),
        Key::new(
            if windows_style {
                "ctrl-shift-p"
            } else {
                "cmd-alt-p"
            },
            CommandPalette,
            APPLICATION,
        ),
        Key::new(&format!("{command}-shift-a"), FindTab, APPLICATION),
        Key::new(
            &format!("{command}-alt-shift-f"),
            AdvancedSearch,
            APPLICATION,
        ),
        Key::new("f1", FeatureGuide, APPLICATION),
        Key::new("escape", CancelFileDrag, Some("XfmDraggingFile")),
        Key::new(&format!("{command}-t"), NewDirectoryTab, APPLICATION),
        Key::new(&format!("{command}-w"), CloseDirectoryTab, APPLICATION),
        Key::new("ctrl-tab", NextDirectoryTab, APPLICATION),
        Key::new("ctrl-shift-tab", PreviousDirectoryTab, APPLICATION),
        Key::new(&format!("{command}-l"), FocusAddress, APPLICATION),
        Key::new(
            if windows_style { "alt-left" } else { "cmd-[" },
            NavigateBack,
            NAVIGATION,
        ),
        Key::new(
            if windows_style { "alt-right" } else { "cmd-]" },
            NavigateForward,
            NAVIGATION,
        ),
        Key::new(
            if windows_style { "alt-up" } else { "cmd-up" },
            NavigateUp,
            LIST,
        ),
        Key::new("f5", RefreshDirectory, APPLICATION),
        Key::new(&format!("{command}-r"), RefreshDirectory, APPLICATION),
        Key::new("f6", SwitchPane, APPLICATION),
        Key::new(&format!("{command}-alt-w"), NewWorkspace, APPLICATION),
        Key::new(
            &format!("{command}-alt-shift-w"),
            ManageWorkspaces,
            APPLICATION,
        ),
        Key::new(&format!("{command}-2"), ToggleDual, APPLICATION),
        Key::new(&format!("{command}-shift-l"), LinkBrowse, NAVIGATION),
        Key::new(&format!("{command}-shift-c"), ToggleCompare, NAVIGATION),
        Key::new(&format!("{command}-alt-c"), CompareDeep, NAVIGATION),
        Key::new(
            if windows_style {
                "ctrl-alt-h"
            } else {
                "cmd-alt-shift-c"
            },
            CompareHash,
            NAVIGATION,
        ),
        Key::new(&format!("{command}-shift-d"), SelectDiff, NAVIGATION),
        Key::new(&format!("{command}-shift-x"), ClearDiff, NAVIGATION),
        Key::new(&format!("{command}-b"), ToggleSidebar, APPLICATION),
        Key::new(
            if windows_style {
                "alt-p"
            } else {
                "cmd-shift-p"
            },
            TogglePreviewPane,
            APPLICATION,
        ),
        Key::new(&format!("{command}-shift-."), ToggleHidden, APPLICATION),
        Key::new(&format!("{command}-alt-t"), OpenConsole, APPLICATION),
        Key::new(&format!("{command}-j"), ToggleTools, Some("Xfm")),
        Key::new(&format!("{command}-shift-b"), ToggleCollection, APPLICATION),
        Key::new(&format!("{command}-alt-b"), AddToCollection, LIST),
        Key::new(&format!("{command}-shift-f"), FocusSearch, SEARCH_CONTEXT),
        Key::new(&format!("{command}-f"), FocusFilter, SEARCH_CONTEXT),
        Key::new("escape", CloseFilter, Some(FILTER)),
        Key::new(
            &format!("{command}-a"),
            SelectAll,
            Some("XfmFileList || XfmStation"),
        ),
        Key::new(&format!("{command}-shift-n"), CreateFolder, LIST),
        Key::new(&format!("{command}-alt-n"), CreateFile, LIST),
        Key::new("f2", RenameItem, LIST),
        Key::new(&format!("{command}-shift-g"), ManageFileTags, LIST),
        Key::new(&format!("{command}-shift-r"), BatchRename, LIST),
        Key::new("escape", CancelInlineRename, Some("XfmRename")),
        Key::new(&format!("{command}-z"), UndoFile, LIST),
        Key::new(&format!("{command}-y"), RedoFile, LIST),
        Key::new(&format!("{command}-c"), CopyItems, LIST),
        Key::new(
            &format!("{command}-v"),
            PasteItems,
            Some("XfmFileList || XfmStation"),
        ),
        Key::new("f7", CopyOtherPane, LIST),
        Key::new(&format!("{command}-x"), CutItems, LIST),
        Key::new("shift-f7", MoveOtherPane, LIST),
        Key::new("escape", ClearSelection, LIST),
        Key::new("enter", OpenSelection, LIST),
        Key::new("left", ListLeft, LIST),
        Key::new("right", OpenDirectorySelection, LIST),
        Key::new("up", RowUp, LIST),
        Key::new("down", RowDown, LIST),
        Key::new("home", RowFirst, LIST),
        Key::new("end", RowLast, LIST),
        Key::new("pageup", RowPageUp, LIST),
        Key::new("pagedown", RowPageDown, LIST),
        Key::new("shift-up", ExtendUp, LIST),
        Key::new("shift-down", ExtendDown, LIST),
        Key::new("shift-home", ExtendFirst, LIST),
        Key::new("shift-end", ExtendLast, LIST),
        Key::new("shift-pageup", ExtendPageUp, LIST),
        Key::new("shift-pagedown", ExtendPageDown, LIST),
    ];
    bindings.extend([
        Key::new(PREVIEW_KEY, QuickPreview, PREVIEW),
        Key::new(ALTERNATE_PREVIEW_KEY, AlternatePreview, PREVIEW),
        Key::new(
            if windows_style {
                "delete"
            } else {
                "cmd-backspace"
            },
            DeleteSelected,
            LIST,
        ),
        Key::new(
            if windows_style {
                "shift-delete"
            } else {
                "cmd-alt-backspace"
            },
            PermanentDelete,
            LIST,
        ),
        Key::new(
            if windows_style {
                "ctrl-shift-delete"
            } else {
                "cmd-ctrl-backspace"
            },
            FastDelete,
            LIST,
        ),
        Key::new(
            if cfg!(windows) { "ctrl-d" } else { "" },
            RecycleSelected,
            LIST,
        ),
        Key::new(
            if windows_style { "alt-enter" } else { "cmd-i" },
            FileDetails,
            APPLICATION,
        ),
        Key::new("", AnalyzeSpace, APPLICATION),
        Key::new("", FindDuplicates, APPLICATION),
        Key::new("", DissolveFolders, LIST),
        Key::new("", FileChecksum, APPLICATION),
        Key::new("", BrowseTrash, APPLICATION),
        #[cfg(windows)]
        Key::new("", BrowseComputer, APPLICATION),
        Key::new(
            if cfg!(windows) {
                "ctrl-shift-m"
            } else {
                "ctrl-alt-m"
            },
            ColumnBrowser,
            NAVIGATION,
        ),
        Key::new("", EditZip, APPLICATION),
    ]);
    if cfg!(target_os = "macos") {
        bindings.push(Key::new("cmd-alt-v", PasteMoveItems, LIST));
        bindings.push(Key::new("cmd-q", QuitXfm, None));
    }
    #[cfg(windows)]
    bindings.extend([
        Key::new("ctrl-shift-e", ExpandSelectionTree, LIST),
        Key::new("alt-shift-p", SelectionDetails, LIST),
        Key::new("", CycleFocus, NAVIGATION),
        Key::new("backspace", NavigateUp, LIST),
        Key::new("alt-d", FocusAddress, APPLICATION),
        Key::new("f4", FocusAddress, LIST),
        Key::new("ctrl-e", FocusSearch, SEARCH_CONTEXT),
        Key::new("f3", FocusSearch, LIST),
        Key::new("ctrl-n", DuplicateWindow, LIST),
        Key::new("ctrl-+", FitColumns, LIST),
        Key::new("f11", ZoomWindow, LIST),
        Key::new("shift-f10", ListContextMenu, LIST),
        Key::new("menu", ListContextMenu, LIST),
        Key::new("shift-menu", ExtendedListMenu, LIST),
    ]);
    if cfg!(windows) {
        #[cfg(windows)]
        bindings.extend(tab_keys());
        bindings.extend(views::bindings());
    }
    bindings
}

pub fn list_actions(root: Stateful<Div>, cx: &mut gpui::Context<Workspace>) -> Stateful<Div> {
    let root = views::attach(root, cx);
    #[cfg(windows)]
    let root = attach_tab_keys(root, cx)
        .on_action(|_: &CycleFocus, w, _| w.focus_next())
        .on_action(cx.listener(|this, _: &SelectionDetails, _, cx| {
            this.selection_details = !this.selection_details;
            cx.notify()
        }))
        .on_action(cx.listener(|this, _: &ExpandSelectionTree, w, cx| {
            let id = this.active;
            if !this.pane(id).tab().tree_active() {
                this.toggle_tree(id, w, cx);
            }
            if this.pane(id).tab().tree_active() {
                this.tree_arrow(true, w, cx);
            }
        }))
        .on_action(|_: &ZoomWindow, w, _| w.zoom_window())
        .on_action(cx.listener(|this, _: &ListContextMenu, w, cx| this.keyboard_menu(false, w, cx)))
        .on_action(
            cx.listener(|this, _: &ExtendedListMenu, w, cx| this.keyboard_menu(true, w, cx)),
        );
    // 工作区按窗口动态增删, 在 GPUI 固定命令处理后再匹配, 保留按键重复标志
    let root =
        root.on_key_down(cx.listener(Workspace::workspace_key))
            .on_action(cx.listener(|this, _: &SelectAll, w, cx| {
                if !this.select_station_items(w, cx) {
                    this.select_all(cx)
                }
            }))
            .on_action(cx.listener(|this, _: &ClearSelection, window, cx| {
                if this.close_queue(cx) {
                    return;
                }
                let search = &this.pane(this.file_target()).tab().search;
                if search.active() || search.instant_open() {
                    this.close_filter(this.file_target(), window, cx)
                } else {
                    this.clear_selection(cx)
                }
            }))
            .on_action(cx.listener(|this, _: &OpenSelection, window, cx| {
                this.open_selection(false, window, cx)
            }))
            .on_action(cx.listener(|this, _: &OpenDirectorySelection, window, cx| {
                if !this.step_preview_photo(1, window, cx)
                    && !this.photo_horizontal(true, cx)
                    && !this.tree_arrow(true, window, cx)
                {
                    this.open_selection(true, window, cx)
                }
            }))
            .on_action(cx.listener(|this, _: &ListLeft, window, cx| {
                if !this.step_preview_photo(-1, window, cx)
                    && !this.column_left(window, cx)
                    && !this.photo_horizontal(false, cx)
                    && !this.tree_arrow(false, window, cx)
                {
                    this.up(window, cx);
                }
            }));
    let root = {
        use crate::operations::FileCommand;
        use xfm_core::DeleteMode;
        root.on_action(cx.listener(|this, _: &DeleteSelected, window, cx| {
            this.file_command(
                this.file_target(),
                FileCommand::Delete(None),
                None,
                window,
                cx,
            )
        }))
        .on_action(cx.listener(|this, _: &PermanentDelete, window, cx| {
            this.file_command(
                this.file_target(),
                FileCommand::Delete(Some(DeleteMode::Permanent)),
                None,
                window,
                cx,
            )
        }))
        .on_action(cx.listener(|this, _: &FastDelete, window, cx| {
            this.file_command(
                this.file_target(),
                FileCommand::Delete(Some(DeleteMode::Fast)),
                None,
                window,
                cx,
            )
        }))
        .on_action(cx.listener(|this, _: &RecycleSelected, window, cx| {
            this.file_command(
                this.file_target(),
                FileCommand::Delete(Some(DeleteMode::Recycle)),
                None,
                window,
                cx,
            )
        }))
    };
    let root = root
        .on_action(
            cx.listener(|this, _: &QuickPreview, window, cx| this.toggle_preview(window, cx)),
        )
        .on_action(
            cx.listener(|this, _: &AlternatePreview, window, cx| {
                this.alternate_preview(window, cx)
            }),
        );
    macro_rules! motions {
        ($node:expr; $($action:ty => $motion:ident, $extend:literal);+ $(;)?) => {
            $node$(.on_action(cx.listener(|this, _: &$action, _window, cx| {
                if !$extend && matches!(RowMotion::$motion, RowMotion::Up | RowMotion::Down) {
                    let delta = if matches!(RowMotion::$motion, RowMotion::Up) { -1 } else { 1 };
                    if this.step_preview_photo(delta, _window, cx) {
                        return;
                    }
                }
                this.move_selection(RowMotion::$motion, $extend, cx);
                #[cfg(target_os="macos")]
                if !$extend {this.follow_quick_look(_window,cx);}
            })))+
        };
    }
    motions!(root;
        RowUp => Up, false; RowDown => Down, false;
        RowFirst => First, false; RowLast => Last, false;
        RowPageUp => PageUp, false; RowPageDown => PageDown, false;
        ExtendUp => Up, true; ExtendDown => Down, true;
        ExtendFirst => First, true; ExtendLast => Last, true;
        ExtendPageUp => PageUp, true; ExtendPageDown => PageDown, true;
    )
}
