use super::*;
use gpui::{Keystroke, PlatformKeyboardMapper};
use std::collections::{BTreeMap, HashSet};

pub(crate) type Overrides = BTreeMap<String, String>;

pub(crate) struct Shortcut {
    pub id: String,
    pub title: &'static str,
    pub default: String,
    pub(super) binding: KeyBinding,
}

pub(super) fn new_default(id: &str) -> bool {
    matches!(
        id,
        "TabNumber1"
            | "TabNumber2"
            | "TabNumber3"
            | "TabNumber4"
            | "TabNumber5"
            | "TabNumber6"
            | "TabNumber7"
            | "TabNumber8"
            | "TabNumber9"
            | "SelectionDetails"
            | "ExpandSelectionTree"
            | "NewWorkspace"
            | "PasteMoveItems"
            | "ManageWorkspaces"
            | "CommandPalette"
            | "FindTab"
            | "AdvancedSearch"
            | "FeatureGuide"
            | "ManageFileTags"
            | "LinkBrowse"
            | "ToggleCompare"
            | "CompareDeep"
            | "CompareHash"
            | "SelectDiff"
            | "ClearDiff"
            | "UndoFile"
            | "RedoFile"
            | "ListContextMenu.alternate"
            | "ExtendedListMenu"
            | "DuplicateWindow"
            | "FitColumns"
            | "ZoomWindow"
            | "RecycleSelected"
            | "RecycleSelected.alternate"
            | "NavigateUp.backspace"
            | "FocusAddress.alternate"
            | "FocusAddress.f4"
            | "FocusSearch.f3"
            | "FocusSearch.alternate"
    )
}

fn assigned<'a>(id: &str, default: &'a str, overrides: &'a Overrides) -> &'a str {
    if let Some(value) = overrides.get(id) {
        return value;
    }
    // 升级时优先保留用户已分配给其他命令的按键
    if (matches!(id, "TogglePreviewPane" | "AlternatePreview") || new_default(id))
        && overrides.values().any(|key| key == default)
    {
        return "";
    }
    default
}

pub(crate) fn preview_keys(overrides: &Overrides) -> [&str; 2] {
    [
        assigned("QuickPreview", PREVIEW_KEY, overrides),
        assigned("AlternatePreview", ALTERNATE_PREVIEW_KEY, overrides),
    ]
}

impl Shortcut {
    pub(crate) fn native(&self) -> bool {
        let base = self.id.split('.').next().unwrap_or_default();
        base.starts_with("TabNumber")
            || super::views::is_view(base)
            || matches!(
                base,
                "NewDirectoryTab"
                    | "CloseDirectoryTab"
                    | "NextDirectoryTab"
                    | "PreviousDirectoryTab"
                    | "DuplicateWindow"
                    | "ZoomWindow"
                    | "FitColumns"
                    | "FocusAddress"
                    | "NavigateBack"
                    | "NavigateForward"
                    | "NavigateUp"
                    | "RefreshDirectory"
                    | "TogglePreviewPane"
                    | "FocusSearch"
                    | "SelectAll"
                    | "CreateFolder"
                    | "RenameItem"
                    | "CutItems"
                    | "CopyItems"
                    | "PasteItems"
                    | "UndoFile"
                    | "RedoFile"
                    | "ClearSelection"
                    | "ExtendedListMenu"
                    | "ListContextMenu"
                    | "OpenSelection"
                    | "OpenDirectorySelection"
                    | "FileDetails"
                    | "DeleteSelected"
                    | "PermanentDelete"
                    | "RecycleSelected"
                    | "ExpandSelectionTree"
                    | "SelectionDetails"
                    | "CycleFocus"
                    | "CancelInlineRename"
                    | "CancelFileDrag"
            )
            || base.starts_with("Row")
            || base.starts_with("Extend")
    }
    pub fn value<'a>(&'a self, overrides: &'a Overrides) -> &'a str {
        assigned(&self.id, &self.default, overrides)
    }

    pub(crate) fn enabled(&self, quick_preview: bool, station: bool) -> bool {
        match self.id.as_str() {
            "QuickPreview" | "AlternatePreview" => quick_preview,
            "ToggleCollection" | "AddToCollection" => station,
            _ => true,
        }
    }
}

fn title(action: &str, key: &str) -> &'static str {
    match action {
        "QuickPreview" => xfm_core::tr("快速预览"),
        "AlternatePreview" => xfm_core::tr("使用另一种方式预览"),
        "FileDetails" => xfm_core::tr("属性"),
        "DissolveFolders" => xfm_core::tr("解散文件夹"),
        "FindDuplicates" => xfm_core::tr("查找重复文件"),
        "AnalyzeSpace" => xfm_core::tr("空间分析"),
        "FileChecksum" => xfm_core::tr("文件校验值"),
        "BrowseComputer" => xfm_core::tr("此电脑"),
        "BrowseTrash" => xfm_core::tr(if cfg!(windows) {
            "浏览回收站"
        } else {
            "浏览废纸篓"
        }),
        "ColumnBrowser" => xfm_core::tr("分栏浏览"),
        "EditZip" => xfm_core::tr("编辑 ZIP 压缩包"),
        "CommandPalette" => xfm_core::tr("命令面板"),
        "OpenSettings" => xfm_core::tr("打开设置"),
        "NewDirectoryTab" => xfm_core::tr("新建标签页"),
        "CloseDirectoryTab" => xfm_core::tr("关闭标签页"),
        "NextDirectoryTab" => xfm_core::tr("下一标签页"),
        "PreviousDirectoryTab" => xfm_core::tr("上一标签页"),
        "DuplicateWindow" => xfm_core::tr("在新窗口打开当前目录"),
        "TabNumber1" => xfm_core::tr("切换到标签页 1"),
        "TabNumber2" => xfm_core::tr("切换到标签页 2"),
        "TabNumber3" => xfm_core::tr("切换到标签页 3"),
        "TabNumber4" => xfm_core::tr("切换到标签页 4"),
        "TabNumber5" => xfm_core::tr("切换到标签页 5"),
        "TabNumber6" => xfm_core::tr("切换到标签页 6"),
        "TabNumber7" => xfm_core::tr("切换到标签页 7"),
        "TabNumber8" => xfm_core::tr("切换到标签页 8"),
        "TabNumber9" => xfm_core::tr("切换到标签页 9"),
        "SelectionDetails" => xfm_core::tr("显示 / 隐藏详细信息窗格"),
        "ExpandSelectionTree" => xfm_core::tr("在树形列表展开选中目录"),
        "CycleFocus" => xfm_core::tr("循环切换窗口控件"),
        "ZoomWindow" => xfm_core::tr("最大化或还原窗口"),
        "FitColumns" => xfm_core::tr("自动调整所有列宽"),
        "FocusAddress" if key == "f4" || key == "alt-d" => xfm_core::tr("聚焦地址栏(备用)"),
        "FocusAddress" => xfm_core::tr("聚焦地址栏"),
        "NavigateBack" => xfm_core::tr("后退"),
        "NavigateForward" => xfm_core::tr("前进"),
        "NavigateUp" if key == "left" => xfm_core::tr("上级目录(备用)"),
        "NavigateUp" => xfm_core::tr("上级目录"),
        "RefreshDirectory" if key != "f5" => xfm_core::tr("刷新(备用)"),
        "RefreshDirectory" => xfm_core::tr("刷新当前目录"),
        "SwitchPane" => xfm_core::tr("切换面板"),
        "NewWorkspace" => xfm_core::tr("新建工作区"),
        "ManageWorkspaces" => xfm_core::tr("工作区..."),
        "ToggleDual" => xfm_core::tr("切换单栏 / 双栏"),
        "LinkBrowse" => xfm_core::tr("切换同步浏览"),
        "ToggleCompare" => xfm_core::tr("快速比较 / 取消比较"),
        "CompareDeep" => xfm_core::tr("递归比较双栏"),
        "CompareHash" => xfm_core::tr("递归比较内容 (SHA-256)"),
        "SelectDiff" => xfm_core::tr("选中两栏差异项"),
        "ClearDiff" => xfm_core::tr("取消比较并清除标记"),
        "ToggleSidebar" => xfm_core::tr("显示 / 隐藏侧边栏"),
        "TogglePreviewPane" => xfm_core::tr("显示 / 隐藏预览窗格"),
        "ToggleHidden" => xfm_core::tr("显示 / 隐藏隐藏项"),
        "OpenConsole" => xfm_core::tr("终端"),
        "ToggleTools" => xfm_core::tr("显示 / 隐藏工具面板"),
        "ToggleCollection" => xfm_core::tr("显示 / 隐藏文件驿站"),
        "AddToCollection" => xfm_core::tr("加入文件驿站"),
        "FocusSearch" if key == "f3" || key == "ctrl-e" => {
            xfm_core::tr("搜索当前目录及子目录(备用)")
        }
        "FocusSearch" => xfm_core::tr("搜索当前目录及子目录"),
        "FocusFilter" => xfm_core::tr("聚焦搜索栏"),
        "CloseFilter" => xfm_core::tr("清除搜索"),
        "SelectAll" => xfm_core::tr("全选文件列表"),
        "CreateFolder" => xfm_core::tr("新建文件夹"),
        "CreateFile" => xfm_core::tr("新建空文件"),
        "DeleteSelected" => xfm_core::tr("删除(按默认方式)"),
        "PermanentDelete" => xfm_core::tr("永久删除"),
        "FastDelete" => xfm_core::tr("快速删除(永久)"),
        "RecycleSelected" => xfm_core::DeleteMode::Recycle.label(),
        "RenameItem" => xfm_core::tr("重命名"),
        "FindTab" => xfm_core::tr("查找标签页"),
        "AdvancedSearch" => xfm_core::tr("高级搜索"),
        "FeatureGuide" => xfm_core::tr("功能指引"),
        "ManageFileTags" => xfm_core::tr("管理文件标签"),
        "BatchRename" => xfm_core::tr("批量重命名"),
        "CancelInlineRename" => xfm_core::tr("取消重命名"),
        "CancelFileDrag" => xfm_core::tr("取消文件拖动"),
        "CutItems" => xfm_core::tr("剪切文件"),
        "MoveOtherPane" => xfm_core::tr("移动到另一面板"),
        "UndoFile" => xfm_core::tr("撤销文件操作"),
        "RedoFile" => xfm_core::tr("重做文件操作"),
        "CopyItems" => xfm_core::tr("复制文件"),
        "PasteMoveItems" => xfm_core::tr("移动剪贴板中的文件到这里"),
        "PasteItems" => xfm_core::tr("粘贴文件"),
        "CopyOtherPane" => xfm_core::tr("复制到另一面板"),
        "ClearSelection" => xfm_core::tr("取消选择"),
        "ExtendedListMenu" => xfm_core::tr("打开扩展右键菜单"),
        "ListContextMenu" => xfm_core::tr("打开右键菜单"),
        "OpenSelection" => xfm_core::tr("打开所选项目"),
        "OpenDirectorySelection" => xfm_core::tr("进入所选文件夹"),
        "RowUp" => xfm_core::tr("上一项"),
        "RowDown" => xfm_core::tr("下一项"),
        "RowFirst" => xfm_core::tr("第一项"),
        "RowLast" => xfm_core::tr("最后一项"),
        "RowPageUp" => xfm_core::tr("向上翻页"),
        "RowPageDown" => xfm_core::tr("向下翻页"),
        "ExtendUp" => xfm_core::tr("向上扩选"),
        "ExtendDown" => xfm_core::tr("向下扩选"),
        "ExtendFirst" => xfm_core::tr("扩选到第一项"),
        "ExtendLast" => xfm_core::tr("扩选到末项"),
        "ExtendPageUp" => xfm_core::tr("向上扩选一页"),
        "ExtendPageDown" => xfm_core::tr("向下扩选一页"),
        "LightAppearance" => xfm_core::tr("浅色模式"),
        "DarkAppearance" => xfm_core::tr("深色模式"),
        "SystemAppearance" => xfm_core::tr("自动颜色模式"),
        "QuitXfm" => xfm_core::tr("退出 XFM"),
        _ => views::title(action).unwrap_or_else(|| xfm_core::tr("其他命令")),
    }
}

pub(crate) fn catalog() -> Vec<Shortcut> {
    let mut bindings = default_bindings(false);
    bindings.extend([
        KeyBinding::new("", LightAppearance, APPLICATION),
        KeyBinding::new("", DarkAppearance, APPLICATION),
        KeyBinding::new("", SystemAppearance, APPLICATION),
        #[cfg(windows)]
        KeyBinding::new("", QuitXfm, APPLICATION),
    ]);
    let mut seen = HashSet::new();
    bindings
        .into_iter()
        .map(|binding| {
            let default = binding
                .keystrokes()
                .first()
                .map(|stroke| stroke.unparse())
                .unwrap_or_default();
            let name = binding.action().name();
            let action = name.rsplit("::").next().unwrap_or(name);
            // 树形列表单独处理左键,沿用用户已保存的上级目录备用键.
            let action = if action == "ListLeft" {
                "NavigateUp"
            } else {
                action
            };
            let id = if matches!(
                (action, default.as_str()),
                ("NavigateUp", "backspace") | ("FocusSearch", "f3") | ("FocusAddress", "f4")
            ) {
                format!("{action}.{default}")
            } else if seen.insert(action) {
                action.to_owned()
            } else {
                format!("{action}.alternate")
            };
            Shortcut {
                id,
                title: title(action, &default),
                default,
                binding,
            }
        })
        .collect()
}

pub(crate) fn display(value: &str) -> String {
    if value.is_empty() {
        return xfm_core::tr("未设置").into();
    }
    let Ok(stroke) = gpui::Keystroke::parse(value) else {
        return xfm_core::tr("无效").into();
    };
    let mut parts = Vec::new();
    if stroke.modifiers.function {
        parts.push("Fn");
    }
    if stroke.modifiers.control {
        parts.push("Ctrl");
    }
    if stroke.modifiers.alt {
        parts.push(if cfg!(target_os = "macos") {
            "Option"
        } else {
            "Alt"
        });
    }
    if stroke.modifiers.platform {
        parts.push(if cfg!(target_os = "macos") {
            "Command"
        } else {
            "Win"
        });
    }
    if stroke.modifiers.shift {
        parts.push("Shift");
    }
    let key = stroke.key.to_uppercase();
    parts.push(match key.as_str() {
        "BACKSPACE" if cfg!(target_os = "macos") => "Delete",
        "DELETE" if cfg!(target_os = "macos") => "Forward Delete",
        _ => &key,
    });
    parts.join(" + ")
}

pub(super) fn valid(value: &str) -> bool {
    value.is_empty()
        || (value.len() <= 64
            && !value.contains(char::is_whitespace)
            && Keystroke::parse(value).is_ok_and(|stroke| {
                !stroke.key.is_empty()
                    && stroke.unparse() == value
                    && !matches!(
                        stroke.key.as_str(),
                        "control" | "shift" | "alt" | "platform" | "function"
                    )
            }))
}

// GPUI 在 Windows 上会把 Ctrl+Shift+1 报为 Ctrl+!. 使用当前键盘布局恢复
// 数字, 从而使录入,冲突检测,工作区匹配和组合键提示采用同一个表示.
fn shifted_number(stroke: &Keystroke, mapper: &dyn PlatformKeyboardMapper) -> Option<String> {
    if cfg!(windows)
        && stroke.modifiers.control
        && !stroke.modifiers.shift
        && !stroke.key.chars().all(char::is_alphanumeric)
    {
        let mapped = mapper.map_key_equivalent(stroke.clone(), false);
        if mapped.modifiers().shift
            && mapped.key().len() == 1
            && mapped.key().as_bytes()[0].is_ascii_digit()
        {
            return Some(mapped.unparse());
        }
    }
    None
}

pub(crate) fn recorded(stroke: &Keystroke, mapper: &dyn PlatformKeyboardMapper) -> String {
    shifted_number(stroke, mapper).unwrap_or_else(|| stroke.unparse())
}

pub(super) fn normalized(value: &str, mapper: &dyn PlatformKeyboardMapper) -> String {
    if value.starts_with("ctrl-")
        && value.len() <= 64
        && let Ok(stroke) = Keystroke::parse(value)
        && let Some(number) = shifted_number(&stroke, mapper)
    {
        return number;
    }
    value.to_owned()
}

// 取消拖动,关闭筛选,取消重命名,清空选区原本共用 Esc,按输入上下文分派.
pub fn conflict<'a>(
    catalog: &'a [Shortcut],
    saved: &Overrides,
    id: &str,
    value: &str,
) -> Option<&'a Shortcut> {
    let contextual = |key: &str| {
        matches!(
            key,
            "CancelFileDrag" | "CloseFilter" | "CancelInlineRename" | "ClearSelection"
        )
    };
    catalog.iter().find(|other| {
        !value.is_empty()
            && other.id != id
            && other.value(saved) == value
            && !(contextual(id) && contextual(&other.id))
    })
}

pub(crate) fn workspace_conflict<'a>(
    workspaces: &'a xfm_core::Workspaces,
    editing: Option<usize>,
    value: &str,
) -> Option<&'a str> {
    workspaces.saved.iter().enumerate().find_map(|(i, item)| {
        (!value.is_empty() && Some(i) != editing && item.shortcut == value)
            .then_some(item.name.as_str())
    })
}

fn workspace_stroke(stroke: &Keystroke) -> bool {
    let key = stroke.key.as_str();
    let m = stroke.modifiers;
    // 普通字符留给输入法与键盘定位, Windows 徽标键留给系统
    let function = key
        .strip_prefix('f')
        .and_then(|s| s.parse::<u8>().ok())
        .is_some_and(|n| (1..=24).contains(&n));
    !(cfg!(windows) && m.platform)
        && (function
            || ((m.control || m.alt || m.platform)
                && key.len() == 1
                && key.as_bytes()[0].is_ascii_alphanumeric()))
}

pub(crate) fn check_workspace_key(
    desktop: &xfm_core::DesktopPreferences,
    workspaces: &xfm_core::Workspaces,
    index: usize,
    value: &str,
    mapper: &dyn PlatformKeyboardMapper,
) -> Result<(), String> {
    if value.is_empty() {
        return Ok(());
    }
    if !valid(value) || !Keystroke::parse(value).is_ok_and(|k| workspace_stroke(&k)) {
        return Err(xfm_core::tr("请使用修饰键加字母或数字, 或使用 F1 到 F24").into());
    }
    if let Some(name) = workspace_conflict(workspaces, Some(index), value) {
        return Err(xfm_core::i18n::render(
            "已用于工作区 [{name}]",
            &[name.to_string()],
        ));
    }
    #[cfg(windows)]
    if desktop.view.external.summon == value {
        return Err(xfm_core::tr("已用于呼出 XFM").into());
    }
    let entries = catalog();
    let resolved = views::resolve(&entries, desktop, workspaces, mapper);
    if let Some(other) = conflict(&entries, &resolved.keys, "", value) {
        return Err(xfm_core::i18n::render(
            "已用于 [{}]",
            &[other.title.to_string()],
        ));
    }
    // 恢复默认设置也不能让文件命令和工作区占用同一个键
    if let Some(other) = entries
        .iter()
        .find(|spec| spec.default == value && !views::is_view(&spec.id))
    {
        return Err(xfm_core::i18n::render(
            "已为 [{}] 保留",
            &[other.title.to_string()],
        ));
    }
    if matches!(value, "alt-f4" | "cmd-h" | "cmd-m" | "alt-cmd-h") {
        return Err(xfm_core::tr("请避开系统窗口快捷键").into());
    }
    Ok(())
}

pub(crate) fn workspace_target(
    workspaces: &xfm_core::Workspaces,
    event: &gpui::KeyDownEvent,
    mapper: &dyn PlatformKeyboardMapper,
) -> Option<usize> {
    if event.is_held || workspaces.saved.is_empty() {
        return None;
    }
    let stroke = &event.keystroke;
    let value = if workspace_stroke(stroke) {
        stroke.unparse()
    } else {
        if stroke.modifiers.platform {
            return None;
        }
        shifted_number(stroke, mapper)?
    };
    workspaces
        .saved
        .iter()
        .position(|item| item.shortcut == value)
}

pub(crate) fn install(
    cx: &mut App,
    desktop: &xfm_core::DesktopPreferences,
    workspaces: &xfm_core::Workspaces,
) {
    let catalog = catalog();
    let station = !desktop.view.hide_collection;
    let resolved = views::resolve(&catalog, desktop, workspaces, cx.keyboard_mapper().as_ref());
    let names: HashSet<_> = catalog
        .iter()
        .map(|spec| spec.binding.action().name())
        .collect();
    // GPUI 没有按动作移除绑定的接口.保留输入框,菜单等组件原有的绑定和优先级.
    let mut keys: Vec<_> = cx
        .key_bindings()
        .borrow()
        .bindings()
        .filter(|key| !names.contains(key.action().name()))
        .cloned()
        .collect();
    for spec in &catalog {
        if (desktop.quick_tools.disable_tags && spec.id == "ManageFileTags")
            || !spec.enabled(desktop.quick_preview, station)
        {
            continue;
        }
        let value = spec.value(&resolved.keys);
        if value.is_empty() {
            continue;
        }
        if (value == spec.default && !views::is_view(&spec.id)) || !valid(value) {
            if !spec.default.is_empty() {
                keys.push(spec.binding.clone());
            }
            continue;
        }
        if let Ok(binding) = KeyBinding::load(
            value,
            spec.binding.action().boxed_clone(),
            spec.binding.predicate(),
            false,
            None,
            cx.keyboard_mapper().as_ref(),
        ) {
            keys.push(binding);
        }
    }
    cx.clear_key_bindings();
    cx.bind_keys(keys);
    // AppKit 在安装菜单时读取按键映射, 改键后同步原生菜单的按键提示
    crate::window::set_application_menus(cx, station, !desktop.quick_tools.disable_tags);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn workspace_shortcuts_follow_their_layout_and_ignore_repeats() {
        use xfm_core::{NamedWorkspace, WorkspaceLayout, Workspaces};
        let mut spaces = Workspaces::default();
        for (name, key) in [("休息", "f8"), ("工作", "ctrl-alt-1")] {
            spaces.saved.push(NamedWorkspace {
                name: name.into(),
                shortcut: key.into(),
                layout: WorkspaceLayout {
                    panes: Default::default(),
                    active: 0,
                    dual: false,
                    stacked: false,
                    split: 0.5,
                    stacked_split: 0.5,
                },
            });
        }
        let desktop = xfm_core::DesktopPreferences::default();
        let mut event = gpui::KeyDownEvent {
            keystroke: Keystroke::parse("ctrl-alt-1").unwrap(),
            is_held: false,
        };
        assert_eq!(
            workspace_target(&spaces, &event, &gpui::DummyKeyboardMapper),
            Some(1)
        );
        event.is_held = true;
        assert_eq!(
            workspace_target(&spaces, &event, &gpui::DummyKeyboardMapper),
            None
        );
        event.is_held = false;
        assert!(
            check_workspace_key(
                &desktop,
                &spaces,
                1,
                "ctrl-alt-1",
                &gpui::DummyKeyboardMapper
            )
            .is_ok()
        );
        assert!(
            check_workspace_key(
                &desktop,
                &spaces,
                0,
                "ctrl-alt-1",
                &gpui::DummyKeyboardMapper
            )
            .unwrap_err()
            .contains("工作")
        );
        spaces.saved.remove(0);
        spaces.saved[0].name = "项目".into();
        assert_eq!(
            workspace_conflict(&spaces, None, "ctrl-alt-1"),
            Some("项目")
        );
        assert_eq!(
            workspace_target(&spaces, &event, &gpui::DummyKeyboardMapper),
            Some(0)
        );
        assert!(check_workspace_key(&desktop, &spaces, 0, "", &gpui::DummyKeyboardMapper).is_ok());
        spaces.saved[0].shortcut.clear();
        assert_eq!(
            workspace_target(&spaces, &event, &gpui::DummyKeyboardMapper),
            None
        );
    }

    #[test]
    fn workspace_bindings_respect_typing_commands_and_summon() {
        let mut desktop = xfm_core::DesktopPreferences::default();
        let spaces = xfm_core::Workspaces::default();
        let allowed = |d: &xfm_core::DesktopPreferences, k: &str| {
            check_workspace_key(d, &spaces, 0, k, &gpui::DummyKeyboardMapper).is_ok()
        };
        for key in [
            "a", "shift-b", "1", "space", "escape", "alt-f4", "f5", "f25",
        ] {
            assert!(!allowed(&desktop, key), "{key}");
        }
        assert!(allowed(&desktop, "f8"));
        desktop
            .shortcuts
            .insert("RefreshDirectory".into(), "f8".into());
        assert!(!allowed(&desktop, "f8"));
        assert!(!allowed(&desktop, "f5"));
        #[cfg(windows)]
        {
            desktop.view.external.summon = "ctrl-alt-2".into();
            assert!(!allowed(&desktop, "ctrl-alt-2"));
            assert!(!allowed(&desktop, "win-1"));
        }
        #[cfg(target_os = "macos")]
        assert!(allowed(&desktop, "alt-cmd-1"));
    }

    #[cfg(windows)]
    #[test]
    fn menu_keys_do_not_steal_an_existing_shortcut() {
        let saved = Overrides::from([("FocusSearch".into(), "menu".into())]);
        let entries = catalog();
        let value = |id: &str| entries.iter().find(|s| s.id == id).unwrap().value(&saved);
        assert_eq!(value("ListContextMenu"), "shift-f10");
        assert_eq!(value("ListContextMenu.alternate"), "");
        assert_eq!(value("ExtendedListMenu"), "shift-menu");
    }

    #[test]
    fn move_paste_respects_existing_shortcuts() {
        let saved = Overrides::from([("FocusSearch".into(), "alt-cmd-v".into())]);
        assert_eq!(assigned("PasteMoveItems", "alt-cmd-v", &saved), "");
        assert_eq!(
            assigned("PasteMoveItems", "alt-cmd-v", &Overrides::new()),
            "alt-cmd-v"
        );
    }

    #[test]
    #[cfg(windows)]
    fn windows_commands_respect_existing_keys() {
        let entries = catalog();
        let item = |id: &str| entries.iter().find(|e| e.id == id).unwrap();
        assert_eq!(item("TabNumber2").default, "");
        assert_eq!(item("ToggleDual").default, "ctrl-2");
        assert!(!item("ToggleDual").native());
        assert!(item("SelectionDetails").native());
        let saved = Overrides::from([("OpenSettings".into(), "ctrl-1".into())]);
        assert_eq!(item("TabNumber1").value(&saved), "");
        assert_eq!(item("TabNumber9").value(&saved), "ctrl-9");
        assert_eq!(item("SwitchPane").default, "f6");
        assert_eq!(item("FocusFilter").default, "ctrl-f");
    }
    #[test]
    fn every_action_has_a_distinct_editable_slot() {
        let entries = catalog();
        let mut ids = HashSet::new();
        let saved = Overrides::new();
        for item in &entries {
            assert!(ids.insert(&item.id));
            assert_ne!(item.title, "其他命令", "{}", item.id);
            assert!(valid(&item.default), "{}", item.default);
            assert!(
                conflict(&entries, &saved, &item.id, &item.default).is_none(),
                "{}",
                item.id
            );
        }
        assert!(ids.contains(&"NewWorkspace".to_string()));
        assert!(ids.contains(&"ManageWorkspaces".to_string()));
        assert!(ids.contains(&"NavigateUp.alternate".to_string()));
        assert!(ids.contains(&"RefreshDirectory.alternate".to_string()));
    }

    #[test]
    fn preview_pane_preserves_space_and_existing_custom_bindings() {
        let entries = catalog();
        let pane = entries
            .iter()
            .find(|item| item.id == "TogglePreviewPane")
            .unwrap();
        let quick = entries
            .iter()
            .find(|item| item.id == "QuickPreview")
            .unwrap();
        let mut saved = Overrides::new();
        #[cfg(windows)]
        assert_eq!(pane.value(&saved), "alt-p");
        assert_eq!(quick.value(&saved), "space");
        saved.insert("RefreshDirectory".into(), pane.default.clone());
        assert_eq!(pane.value(&saved), "");
        saved.insert(pane.id.clone(), "f8".into());
        assert_eq!(pane.value(&saved), "f8");
        assert_eq!(quick.value(&saved), "space");
    }

    #[test]
    fn alternate_preview_shares_the_switch_and_respects_prior_shortcuts() {
        let entries = catalog();
        let command = |name: &str| entries.iter().find(|item| item.id == name).unwrap();
        let quick = command("QuickPreview");
        let alternate = command("AlternatePreview");
        let mut saved = Overrides::new();
        assert_eq!(quick.value(&saved), "space");
        assert_eq!(alternate.value(&saved), "shift-space");
        for action in [quick, alternate] {
            assert!(action.enabled(true, false));
            assert!(!action.enabled(false, true));
        }
        assert!(command("TogglePreviewPane").enabled(false, false));
        saved.insert(quick.id.clone(), "shift-space".into());
        assert_eq!(quick.value(&saved), "shift-space");
        assert_eq!(alternate.value(&saved), "");
        assert_eq!(preview_keys(&saved), ["shift-space", ""]);
        saved.insert(alternate.id.clone(), "f8".into());
        assert_eq!(alternate.value(&saved), "f8");
        saved.remove(&quick.id);
        assert_eq!(quick.value(&saved), "space");
        assert_eq!(alternate.value(&saved), "f8");
        assert_eq!(preview_keys(&saved), ["space", "f8"]);
    }

    #[test]
    fn clears_and_reassigns_shortcuts_without_touching_alternates() {
        let entries = catalog();
        let mut saved = Overrides::new();
        assert!(conflict(&entries, &saved, "NewDirectoryTab", "f5").is_some());
        saved.insert("RefreshDirectory".into(), String::new());
        assert!(conflict(&entries, &saved, "NewDirectoryTab", "f5").is_none());
        assert!(
            conflict(
                &entries,
                &saved,
                "NewDirectoryTab",
                if cfg!(windows) { "ctrl-r" } else { "cmd-r" }
            )
            .is_some()
        );
        assert!(!valid("ctrl-a ctrl-b"));
    }
}
