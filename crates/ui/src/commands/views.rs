//! 显示方式使用稳定的命令名. 数字顺序与目录配置中的历史下标无关.
use super::{
    LIST, Workspace,
    shortcuts::{self, Overrides, Shortcut},
};
use crate::display::Display;
use gpui::{App, Context, Div, KeyBinding, Stateful, Window, actions, prelude::*};
use gpui_component::WindowExt;
use xfm_core::{DesktopPreferences, ViewKeys, Workspaces, tr};

struct Choice {
    id: &'static str,
    mode: Option<Display>,
    primary: &'static str,
    secondary: &'static str,
}

// 保留已有的两档配置值和分栏浏览默认键. Mac 使用不占用 Command+2,
// 也不依赖 Shift 将数字映射成符号的组合
macro_rules! primary {
    ($key:literal) => {
        if cfg!(target_os = "macos") {
            concat!("ctrl-alt-", $key)
        } else {
            concat!("ctrl-shift-", $key)
        }
    };
}
macro_rules! secondary {
    ($key:literal) => {
        if cfg!(target_os = "macos") {
            concat!("ctrl-cmd-", $key)
        } else {
            concat!("ctrl-alt-", $key)
        }
    };
}
pub(super) const COLUMN_KEY: &str = primary!("m");

// GPUI 为每项命令注册独立的动作类型. 在一处维护按键,视图和动作的对应关系.
macro_rules! view_commands {
    ($($digit:literal => $action:ident, $mode:expr;)+) => {
        actions!(xfm, [$($action),+]);
        const CHOICES: &[Choice] = &[$(Choice {
            id: stringify!($action),
            mode: $mode,
            primary: primary!($digit),
            secondary: secondary!($digit),
        }),+, Choice {
            id: "ColumnBrowser",
            mode: None,
            primary: COLUMN_KEY,
            secondary: secondary!("m"),
        }];
        pub(super) fn bindings() -> Vec<KeyBinding> {
            vec![$(KeyBinding::new(primary!($digit), $action, LIST)),+]
        }
        pub(super) fn attach(root: Stateful<Div>, cx: &mut Context<Workspace>) -> Stateful<Div> {
            root$(.on_action(cx.listener(|this, _: &$action, window, cx| {
                apply(this, $mode, window, cx)
            })))+
        }
    };
}

view_commands! {
    1 => ViewThumbnails, Some(Display::Thumbnails);
    2 => ViewLarge, Some(Display::Large);
    3 => ViewMedium, Some(Display::Medium);
    4 => ViewSmall, Some(Display::Small);
    5 => ViewList, Some(Display::List);
    6 => ViewDetails, Some(Display::Details);
    7 => ViewTiles, Some(Display::Tiles);
    8 => ViewPreview, Some(Display::Preview);
    0 => ViewPhotos, Some(Display::Photos);
    9 => ResetViewZoom, None;
}

fn apply(
    owner: &mut Workspace,
    mode: Option<Display>,
    win: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let pane = owner.file_target();
    if owner.privacy.active()
        || win.has_active_dialog(cx)
        || !owner.pane(pane).list_focus.is_focused(win)
    {
        return;
    }
    if let Some(mode) = mode {
        owner.set_display(pane, mode, win, cx);
    } else {
        owner.reset_zoom(pane, win, cx);
    }
}

fn choice(id: &str) -> Option<&'static Choice> {
    CHOICES.iter().find(|c| c.id == id)
}

pub(crate) fn is_view(id: &str) -> bool {
    choice(id).is_some()
}

pub(super) fn title(id: &str) -> Option<&'static str> {
    choice(id).map(|c| match c.mode {
        Some(mode) => mode.item().1,
        None if c.id == "ColumnBrowser" => tr("分栏浏览"),
        None => tr("恢复当前视图的标准大小"),
    })
}

pub(crate) fn hint(mode: Display, cx: &App) -> Option<String> {
    let command = CHOICES.iter().find(|c| c.mode == Some(mode))?;
    command_hint(command.id, cx)
}

pub(crate) fn command_hint(id: &str, cx: &App) -> Option<String> {
    // 菜单显示实际生效的组合, 包括冲突时跳过的项和用户自定义的按键.
    let map = cx.key_bindings();
    let map = map.borrow();
    let binding = map
        .bindings()
        .find(|binding| binding.action().name().rsplit("::").next() == Some(id))?;
    Some(shortcuts::display(&binding.keystrokes().first()?.unparse()))
}

impl Choice {
    fn proposed<'a>(&self, mode: ViewKeys, custom: &'a Overrides) -> &'a str {
        match mode {
            ViewKeys::Off => "",
            ViewKeys::Shift => self.primary,
            ViewKeys::Alt => self.secondary,
            // 从第二档预设进入自定义时, 为新增的分栏命令沿用同一组修饰键
            ViewKeys::Custom
                if self.id == "ColumnBrowser"
                    && !custom.contains_key(self.id)
                    && custom
                        .get("ResetViewZoom")
                        .is_some_and(|s| s == secondary!(9)) =>
            {
                self.secondary
            }
            ViewKeys::Custom => custom.get(self.id).map_or(self.primary, String::as_str),
        }
    }
}

pub(crate) fn switch_scheme(desktop: &mut DesktopPreferences, mode: ViewKeys) {
    // 仅首次进入自定义时以当前预设为起点. 切换到其他方案不会抹掉曾经录入的组合.
    if mode == ViewKeys::Custom
        && desktop.view_keys == ViewKeys::Alt
        && !desktop.shortcuts.keys().any(|id| is_view(id))
    {
        for c in CHOICES {
            desktop
                .shortcuts
                .insert(c.id.to_owned(), c.secondary.to_owned());
        }
    }
    desktop.view_keys = mode;
}

pub(crate) fn seed_custom(raw: &mut Overrides, active: &Overrides) {
    for c in CHOICES {
        if let Some(value) = active.get(c.id) {
            raw.insert(c.id.to_owned(), value.clone());
        }
    }
}

pub(crate) struct Resolved {
    pub keys: Overrides,
    pub skipped: Vec<String>,
}

pub(crate) fn resolve(
    entries: &[Shortcut],
    desktop: &DesktopPreferences,
    spaces: &Workspaces,
    mapper: &dyn gpui::PlatformKeyboardMapper,
) -> Resolved {
    let mut keys = Overrides::new();
    let mut skipped = Vec::new();
    for (id, value) in &desktop.shortcuts {
        if !is_view(id) {
            keys.insert(id.clone(), shortcuts::normalized(value, mapper));
        }
    }
    // 新增命令不能抢占旧版已分配给工作区或全局呼出键的组合
    for spec in entries.iter().filter(|e| shortcuts::new_default(&e.id)) {
        if desktop.shortcuts.contains_key(&spec.id) {
            continue;
        }
        #[cfg(windows)]
        let summoned = desktop.view.external.summon == spec.default;
        #[cfg(not(windows))]
        let summoned = false;
        if summoned
            || desktop.shortcuts.values().any(|key| key == &spec.default)
            || shortcuts::workspace_conflict(spaces, None, &spec.default).is_some()
        {
            keys.insert(spec.id.clone(), String::new());
        }
    }
    // 先从命令表中移除未选用的方案, 再按优先级分配, 避免旧键继续拦截输入.
    for c in CHOICES {
        keys.insert(c.id.to_owned(), String::new());
    }
    for c in CHOICES {
        let proposed = c.proposed(desktop.view_keys, &desktop.shortcuts);
        if proposed.is_empty() || !shortcuts::valid(proposed) {
            continue;
        }
        let key = shortcuts::normalized(proposed, mapper);
        #[cfg(windows)]
        let summoned = desktop.view.external.summon == key;
        #[cfg(not(windows))]
        let summoned = false;
        let used = if let Some(name) = shortcuts::workspace_conflict(spaces, None, &key) {
            Some(xfm_core::i18n::render(
                "已用于工作区 [{name}]",
                &[name.to_owned()],
            ))
        } else if summoned {
            Some(tr("已用于呼出 XFM").to_owned())
        } else {
            shortcuts::conflict(entries, &keys, c.id, &key)
                .map(|other| xfm_core::i18n::render("已用于 [{}]", &[other.title.to_owned()]))
        };
        if let Some(reason) = used {
            skipped.push(format!("{}  {reason}", shortcuts::display(&key)));
        } else {
            keys.insert(c.id.to_owned(), key);
        }
    }
    Resolved { keys, skipped }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use gpui::DummyKeyboardMapper;
    use xfm_core::{NamedWorkspace, WorkspaceLayout};

    fn resolved(prefs: &DesktopPreferences, spaces: &Workspaces) -> Resolved {
        resolve(&shortcuts::catalog(), prefs, spaces, &DummyKeyboardMapper)
    }

    fn workspace_with_shortcut(key: &str) -> Workspaces {
        let mut spaces = Workspaces::default();
        spaces.saved.push(NamedWorkspace {
            name: "Example".into(),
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
        spaces
    }

    #[test]
    fn history_and_dual_defaults_yield_to_saved_workspaces_commands_and_summon() {
        let catalog = shortcuts::catalog();
        for (id, key) in [
            ("UndoFile", "ctrl-z"),
            ("RedoFile", "ctrl-y"),
            ("LinkBrowse", "ctrl-shift-l"),
            ("ToggleCompare", "ctrl-shift-c"),
            ("CompareDeep", "ctrl-alt-c"),
            ("CompareHash", "ctrl-alt-h"),
            ("SelectDiff", "ctrl-shift-d"),
            ("ClearDiff", "ctrl-shift-x"),
        ] {
            let action = catalog.iter().find(|s| s.id == id).unwrap();
            let mut prefs = DesktopPreferences::default();
            let mut spaces = workspace_with_shortcut(key);
            assert_eq!(action.value(&resolved(&prefs, &spaces).keys), "");
            assert_eq!(spaces.saved[0].shortcut, key);
            spaces.saved.clear();
            assert_eq!(action.value(&resolved(&prefs, &spaces).keys), key);
            prefs.view.external.summon = key.into();
            assert_eq!(action.value(&resolved(&prefs, &spaces).keys), "");
            prefs.view.external.summon.clear();
            prefs.shortcuts.insert("QuickPreview".into(), key.into());
            assert_eq!(action.value(&resolved(&prefs, &spaces).keys), "");
            prefs.shortcuts.insert(id.into(), "f8".into());
            assert_eq!(action.value(&resolved(&prefs, &spaces).keys), "f8");
        }
    }

    #[test]
    fn folder_build_does_not_claim_disk_search_shortcut() {
        assert!(
            shortcuts::catalog()
                .iter()
                .all(|s| s.default != "ctrl-alt-f")
        );
    }

    #[test]
    fn digits_target_display_presets_independently_of_directory_ids() {
        let views = [
            Display::Thumbnails,
            Display::Large,
            Display::Medium,
            Display::Small,
            Display::List,
            Display::Details,
            Display::Tiles,
            Display::Preview,
            Display::Photos,
        ];
        let prefs = DesktopPreferences::default();
        let map = resolved(&prefs, &Workspaces::default());
        assert!(map.skipped.is_empty());
        for (i, choice) in CHOICES.iter().enumerate() {
            assert_eq!(choice.mode, views.get(i).copied());
            assert_eq!(
                map.keys[choice.id],
                format!(
                    "ctrl-shift-{}",
                    ["1", "2", "3", "4", "5", "6", "7", "8", "0", "9", "m"][i]
                )
            );
            assert!(title(choice.id).is_some());
        }
        assert_eq!(CHOICES.len(), 11);
        assert!(map.keys.values().all(|key| key != "ctrl-2"));
        assert_eq!(Display::Medium.at_size(40).preset(), Display::Medium);
    }

    #[test]
    fn columns_preserve_zoom_and_follow_custom_view_keys_without_stealing_overrides() {
        let mut prefs = DesktopPreferences::default();
        let spaces = Workspaces::default();
        switch_scheme(&mut prefs, ViewKeys::Alt);
        assert_eq!(
            resolved(&prefs, &spaces).keys["ColumnBrowser"],
            "ctrl-alt-m"
        );
        switch_scheme(&mut prefs, ViewKeys::Custom);
        prefs.shortcuts.remove("ColumnBrowser");
        assert_eq!(
            resolved(&prefs, &spaces).keys["ColumnBrowser"],
            "ctrl-alt-m"
        );
        assert_eq!(
            resolved(&prefs, &spaces).keys["ResetViewZoom"],
            "ctrl-alt-9"
        );
        assert_eq!(
            resolved(&prefs, &workspace_with_shortcut("ctrl-alt-m")).keys["ColumnBrowser"],
            ""
        );
        prefs.shortcuts.insert("ColumnBrowser".into(), "f8".into());
        assert_eq!(resolved(&prefs, &spaces).keys["ColumnBrowser"], "f8");
        prefs
            .shortcuts
            .insert("ColumnBrowser".into(), String::new());
        assert_eq!(resolved(&prefs, &spaces).keys["ColumnBrowser"], "");
    }

    #[test]
    fn off_releases_custom_keys_and_presets_retain_customizations() {
        let spaces = Workspaces::default();
        let mut prefs = DesktopPreferences::default();
        switch_scheme(&mut prefs, ViewKeys::Alt);
        switch_scheme(&mut prefs, ViewKeys::Custom);
        prefs.shortcuts.insert("ViewPhotos".into(), "f10".into());
        prefs.shortcuts.insert("ViewLarge".into(), "f8".into());
        prefs.shortcuts.insert("ViewDetails".into(), String::new());
        let first = resolved(&prefs, &spaces);
        assert_eq!(first.keys["ViewThumbnails"], "ctrl-alt-1");
        assert_eq!(first.keys["ViewPhotos"], "f10");
        assert_eq!(first.keys["ViewLarge"], "f8");
        assert_eq!(first.keys["ViewDetails"], "");
        switch_scheme(&mut prefs, ViewKeys::Off);
        let off = resolved(&prefs, &spaces);
        assert!(CHOICES.iter().all(|item| off.keys[item.id].is_empty()));
        assert!(
            shortcuts::check_workspace_key(
                &prefs,
                &spaces,
                0,
                "ctrl-shift-1",
                &DummyKeyboardMapper
            )
            .is_ok()
        );
        switch_scheme(&mut prefs, ViewKeys::Shift);
        assert_eq!(resolved(&prefs, &spaces).keys["ViewLarge"], "ctrl-shift-2");
        switch_scheme(&mut prefs, ViewKeys::Custom);
        assert_eq!(resolved(&prefs, &spaces).keys, first.keys);
    }

    #[test]
    fn presets_skip_preexisting_keys_then_restore_only_the_released_binding() {
        let mut prefs = DesktopPreferences::default();
        prefs
            .shortcuts
            .insert("QuickPreview".into(), "ctrl-shift-1".into());
        prefs.view.external.summon = "ctrl-shift-2".into();
        let mut spaces = workspace_with_shortcut("ctrl-shift-3");
        let first = resolved(&prefs, &spaces);
        assert_eq!(first.skipped.len(), 3);
        assert!(first.skipped.iter().any(|msg| msg.contains("Example")));
        assert_eq!(first.keys["QuickPreview"], "ctrl-shift-1");
        assert_eq!(first.keys["ViewThumbnails"], "");
        assert_eq!(first.keys["ViewLarge"], "");
        assert_eq!(first.keys["ViewMedium"], "");
        spaces.saved.clear();
        let restored = resolved(&prefs, &spaces);
        assert_eq!(restored.skipped.len(), 2);
        assert_eq!(restored.keys["ViewMedium"], "ctrl-shift-3");
        assert!(
            shortcuts::check_workspace_key(
                &prefs,
                &spaces,
                0,
                "ctrl-shift-3",
                &DummyKeyboardMapper
            )
            .is_err()
        );
    }
}

#[cfg(all(test, target_os = "macos"))]
mod mac_tests {
    use super::*;
    use gpui::DummyKeyboardMapper;

    #[test]
    fn mac_view_keys_follow_catalog_presets_and_custom_overrides() {
        let entries = shortcuts::catalog();
        let spaces = Workspaces::default();
        let mut prefs = DesktopPreferences::default();
        let active = |d: &DesktopPreferences| resolve(&entries, d, &spaces, &DummyKeyboardMapper);
        let defaults = active(&prefs);
        assert_eq!(entries.iter().filter(|s| is_view(&s.id)).count(), 11);
        for (c, digit) in CHOICES
            .iter()
            .zip(["1", "2", "3", "4", "5", "6", "7", "8", "0", "9", "m"])
        {
            let key = format!("ctrl-alt-{digit}");
            let spec = entries.iter().find(|s| s.id == c.id).unwrap();
            assert_eq!(spec.default, key);
            assert_eq!(spec.value(&defaults.keys), key);
        }
        assert_eq!(
            entries
                .iter()
                .find(|e| e.id == "ToggleDual")
                .unwrap()
                .value(&defaults.keys),
            "cmd-2"
        );
        prefs
            .shortcuts
            .insert("QuickPreview".into(), "ctrl-alt-6".into());
        assert_eq!(active(&prefs).keys["ViewDetails"], "");
        assert_eq!(active(&prefs).skipped.len(), 1);
        switch_scheme(&mut prefs, ViewKeys::Alt);
        assert_eq!(active(&prefs).keys["ViewDetails"], "ctrl-cmd-6");
        switch_scheme(&mut prefs, ViewKeys::Custom);
        prefs.shortcuts.insert("ViewDetails".into(), "f8".into());
        assert_eq!(active(&prefs).keys["ViewDetails"], "f8");
        assert_eq!(active(&prefs).keys["ViewPhotos"], "ctrl-cmd-0");
        switch_scheme(&mut prefs, ViewKeys::Off);
        assert!(CHOICES.iter().all(|c| active(&prefs).keys[c.id].is_empty()));
        switch_scheme(&mut prefs, ViewKeys::Custom);
        assert_eq!(active(&prefs).keys["ViewDetails"], "f8");
    }
}
