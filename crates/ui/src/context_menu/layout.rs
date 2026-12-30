use super::builtin::DEFAULT;
use std::collections::HashSet;
use xfm_core::tr;
use xfm_platform::menu_label_key as key;

pub(crate) const LIMIT: usize = 512;

// 只保存用户选择的来源, 标题模式和作用范围. 不保存命令编号, 进程路径或参数.
// 分隔符仅在最后一个字段(第三方标题)中允许. 字段校验同样适用于还原的旧布局.
#[cfg(windows)]
pub(crate) fn leaf_parts(id: &str) -> Option<(&str, &str, &str, &str)> {
    if id.len() > 512 || id.chars().any(char::is_control) {
        return None;
    }
    let mut fields = id.strip_prefix("leaf:")?.splitn(4, '|');
    let (scope, parent, verb, label) = (
        fields.next()?,
        fields.next()?,
        fields.next()?,
        fields.next()?,
    );
    if scope.is_empty()
        || label.trim().is_empty()
        || parent.trim() != parent
        || !xfm_platform::show_shell_command(
            &verb.to_ascii_lowercase(),
            false,
            usize::from(scope != "@"),
        )
        || label.starts_with("XFM - ")
        || open_with_label(parent)
    {
        return None;
    }
    Some((parent, label, verb, scope))
}

#[cfg(windows)]
pub(crate) fn leaf_id(parent: &str, label: &str, verb: &str, scope: &str) -> Option<String> {
    if [parent, verb, scope].iter().any(|s| s.contains('|')) {
        return None;
    }
    // 普通文件和文件夹共用可核实的原生命令. 无父菜单也无 verb 时保留原样例范围
    let scope = if !matches!(scope, "@" | "#" | "") && (!parent.is_empty() || !verb.is_empty()) {
        "*".into()
    } else {
        scope.trim_start_matches('.').to_ascii_lowercase()
    };
    let id = format!("leaf:{scope}|{parent}|{verb}|{label}");
    leaf_parts(&id)?;
    Some(id)
}

#[cfg(windows)]
pub(crate) fn migrate_leaves(
    order: &mut Vec<String>,
    groups: &mut std::collections::BTreeMap<String, String>,
    secondary: &mut Vec<String>,
    hides: &mut xfm_core::MenuHides,
) {
    fn canonical(id: &str) -> Option<String> {
        let (parent, label, verb, scope) = leaf_parts(id)?;
        leaf_id(parent, label, verb, scope)
    }
    // 合并旧版按后缀重复添加的同一命令. 首个位置和分组优先, 保留不同类型的隐藏规则
    let mut seen = HashSet::new();
    let mut moved = Vec::new();
    order.retain_mut(|id| {
        let Some(next) = canonical(id) else {
            return true;
        };
        let group = groups.remove(id);
        if !seen.insert(next.clone()) {
            return false;
        }
        if let Some(group) = group {
            moved.push((next.clone(), group));
        }
        *id = next;
        true
    });
    groups.extend(moved);
    seen.clear();
    secondary.retain_mut(|id| {
        if let Some(next) = canonical(id) {
            *id = next;
            return seen.insert(id.clone());
        }
        true
    });
    for rules in hides.values_mut() {
        let old = std::mem::take(rules);
        for (key, value) in old {
            rules.entry(canonical(&key).unwrap_or(key)).or_insert(value);
        }
    }
}

#[cfg(windows)]
pub(crate) const SOURCES: &[(&str, &str, xfm_platform::PinnedHandler)] = &[
    (
        "source:bandizip",
        "Bandizip",
        xfm_platform::PinnedHandler::Bandizip,
    ),
    (
        "source:7zip",
        "7-Zip",
        xfm_platform::PinnedHandler::SevenZip,
    ),
    (
        "source:winrar",
        "WinRAR",
        xfm_platform::PinnedHandler::WinRar,
    ),
];

#[cfg(windows)]
pub(crate) fn source_id(handler: xfm_platform::PinnedHandler) -> Option<&'static str> {
    SOURCES.iter().find(|s| s.2 == handler).map(|s| s.0)
}
#[cfg(windows)]
pub(crate) fn source_handler(id: &str) -> Option<xfm_platform::PinnedHandler> {
    SOURCES.iter().find(|s| s.0 == id).map(|s| s.2)
}

pub(crate) fn extension_name(id: &str) -> Option<&str> {
    #[cfg(windows)]
    if let Some(name) = id.strip_prefix("branch:") {
        return Some(name);
    }
    id.strip_prefix("ext:")
}

#[cfg(windows)]
pub(crate) fn provider(label: &str) -> Option<&'static str> {
    SOURCES
        .iter()
        .find(|s| label.eq_ignore_ascii_case(s.1))
        .map(|s| s.0)
}

// 原生扩展接管默认模板组, 保留旧配置及用户单独固定, 改组的命令. 取消固定后恢复
#[cfg(windows)]
pub(crate) fn replaced_preset(c: &xfm_core::menu_apps::Command, order: &[String]) -> bool {
    c.template
        && !c.pinned
        && c.group == c.app_name()
        && provider(&c.group).is_some_and(|source| order.iter().any(|id| id == source))
}

pub(crate) fn program_id(id: &str) -> Option<u64> {
    let raw = id.strip_prefix("app:")?;
    if raw.starts_with(['0', '+']) {
        return None;
    }
    raw.parse().ok()
}

// 设置页和弹出菜单共用排序规则. 旧配置不写回, 缺少位置的命令仍放在系统操作之前
pub(crate) fn program_order(
    saved: &[String],
    apps: &[xfm_core::menu_apps::Command],
) -> Vec<String> {
    let mut ids = order(saved);
    let mut placed = 0u64;
    ids.retain(|id| {
        let Some(key) = program_id(id) else {
            return true;
        };
        let Some(i) = apps.iter().position(|c| c.id == key) else {
            return false;
        };
        placed |= 1u64 << i;
        true
    });
    if apps.is_empty() {
        return ids;
    }
    let at = ids
        .iter()
        .position(|s| matches!(s.as_str(), "more" | "win:inline" | "terminal"))
        .unwrap_or(ids.len());
    ids.splice(
        at..at,
        apps.iter()
            .enumerate()
            .filter(|(i, _)| placed & (1u64 << i) == 0)
            .map(|(_, c)| format!("app:{}", c.id)),
    );
    ids
}

#[cfg(windows)]
pub(crate) const OPEN_AS: &str = "win-open-with";

#[cfg(windows)]
pub(crate) fn open_with_label(label: &str) -> bool {
    matches!(
        key(label).as_str(),
        "打开方式" | "開啟方式" | "選擇開啟程式" | "open with" | "プログラムから開く"
    )
}

// 迁移旧版的整批平铺选项, 不改动用户单独固定的其他命令
#[cfg(windows)]
pub(crate) fn fold_windows(order: &mut Vec<String>) {
    let (mut more, mut open) = (false, false);
    order.retain_mut(|id| {
        if matches!(id.as_str(), "win:inline" | "more") {
            *id = "more".into();
            return !std::mem::replace(&mut more, true);
        }
        if id == OPEN_AS || extension_name(id).is_some_and(open_with_label) {
            *id = OPEN_AS.into();
            return !std::mem::replace(&mut open, true);
        }
        true
    })
}

#[cfg(windows)]
pub(crate) fn effective_order(
    saved: &[String],
    apps: &[xfm_core::menu_apps::Command],
) -> Vec<String> {
    let mut ids = program_order(saved, apps);
    if !ids.iter().any(|id| id == OPEN_AS) {
        let at = ids.iter().position(|id| id == "open").map_or(0, |i| i + 1);
        ids.insert(at, OPEN_AS.into());
    }
    ids
}

pub(crate) fn order(saved: &[String]) -> Vec<String> {
    if saved.is_empty() {
        return DEFAULT.iter().map(|r| r.0.to_owned()).collect();
    }
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    #[cfg(windows)]
    let mut extensions = HashSet::new();
    for id in saved.iter().take(LIMIT) {
        if marker(id).is_some() {
            if seen.insert(id.clone()) {
                result.push(id.clone());
            }
            continue;
        }
        #[cfg(target_os = "macos")]
        if program_id(id).is_some() || service_title(id).is_some() {
            if seen.insert(id.clone()) {
                result.push(id.clone());
            }
            continue;
        }
        #[cfg(windows)]
        if id.starts_with("leaf:") {
            if leaf_parts(id).is_some() && seen.insert(id.clone()) {
                result.push(id.clone());
            }
            continue;
        }
        #[cfg(windows)]
        if id == OPEN_AS
            || id == "win:inline"
            || source_handler(id).is_some()
            || program_id(id).is_some()
        {
            let slot = if id == "win:inline" { "more" } else { id };
            if seen.insert(slot.to_owned()) {
                result.push(id.clone());
            }
            continue;
        }
        #[cfg(windows)]
        if let Some(label) = extension_name(id) {
            if id.len() <= 512 && !label.trim().is_empty() && extensions.insert(key(label)) {
                result.push(id.clone());
            }
            continue;
        }
        if id == "|"
            || (id.len() <= 512
                && (id.starts_with("ext:") || DEFAULT.iter().any(|d| d.0 == id))
                && seen.insert(id.clone()))
        {
            result.push(id.clone())
        }
    }
    #[cfg(windows)]
    if SOURCES.iter().any(|(id, ..)| seen.contains(*id)) {
        result.retain(|id| {
            !extension_name(id)
                .and_then(provider)
                .is_some_and(|source| seen.contains(source))
        });
    }
    for &(id, ..) in DEFAULT {
        if id != "|" && seen.insert(id.into()) {
            result.push(id.into())
        }
    }
    result
}

#[cfg(target_os = "macos")]
pub(crate) fn movable(id: &str) -> bool {
    matches!(
        id,
        "terminal"
            | "mac-look"
            | "mac-alias"
            | "mac-services"
            | "mac-shortcuts"
            | "mac-share"
            | "mac-finder"
    )
}

#[cfg(target_os = "macos")]
pub(crate) fn secondary(id: &str, groups: &std::collections::BTreeMap<String, String>) -> bool {
    if !movable(id) {
        return false;
    }
    match groups.get(id).map(String::as_str) {
        Some("@mac:main") => false,
        Some("@mac:more") => true,
        _ => !matches!(id, "mac-share" | "mac-finder"),
    }
}

pub(crate) fn glyph(id: &str) -> &'static str {
    DEFAULT.iter().find(|r| r.0 == id).map_or(
        if cfg!(windows) {
            "menu-windows"
        } else {
            "menu-mac"
        },
        |r| r.2,
    )
}

#[cfg(target_os = "macos")]
pub(crate) fn service_title(id: &str) -> Option<&str> {
    let (bundle, name) = id.strip_prefix("svc:")?.split_once('|')?;
    (id.len() <= 512
        && !bundle.is_empty()
        && !name.trim().is_empty()
        && !id.chars().any(char::is_control))
    .then_some(name)
}

pub(crate) fn marker(id: &str) -> Option<&str> {
    group_name(id.strip_prefix("group:")?)
}

pub(crate) fn title(id: &str) -> String {
    if let Some(name) = marker(id) {
        return name.to_owned();
    }
    #[cfg(target_os = "macos")]
    if let Some(title) = service_title(id) {
        return title.to_owned();
    }
    #[cfg(windows)]
    {
        if id.starts_with("leaf:")
            && let Some((_, label, _, _)) = leaf_parts(id)
        {
            return label.to_owned();
        }
        if id == OPEN_AS {
            return tr("打开方式").into();
        }
        if id == "win:inline" {
            return tr("其他 Windows 操作").into();
        }
        if let Some(s) = SOURCES.iter().find(|s| s.0 == id) {
            return s.1.into();
        }
    }
    if let Some(v) = extension_name(id) {
        return extension_title(v).to_owned();
    }
    if id == "|" {
        return tr("分隔线").into();
    }
    DEFAULT
        .iter()
        .find(|r| r.0 == id)
        .map_or("", |r| tr(r.1))
        .into()
}
pub(crate) fn extension_title(name: &str) -> &str {
    #[cfg(not(windows))]
    {
        name
    }
    #[cfg(windows)]
    match xfm_platform::archive_template(name) {
        Some(template) => tr(template),
        None => name,
    }
}

pub(crate) fn extension_id(label: &str) -> String {
    #[cfg(windows)]
    let name = xfm_platform::archive_template(label).unwrap_or(label);
    #[cfg(not(windows))]
    let name = label;
    format!("ext:{name}")
}

pub(crate) fn builtin_keys() -> impl Iterator<Item = String> {
    DEFAULT.iter().filter(|d| d.0 != "|").map(|d| key(tr(d.1)))
}

pub(crate) fn group_name(value: &str) -> Option<&str> {
    let s = value.trim();
    (!s.is_empty() && s.chars().count() <= 32 && !s.chars().any(char::is_control)).then_some(s)
}

#[cfg(all(windows, test))]
#[test]
fn pinned_commands_follow_real_menus_without_losing_saved_layout() {
    let zip = "leaf:zip||extract|Extract here".to_owned();
    let rar = "leaf:rar||extract|Extract here".to_owned();
    let any = leaf_id("", "Extract here", "extract", "7z").unwrap();
    assert_eq!(any, "leaf:*||extract|Extract here");
    let mut saved = vec!["open".into(), zip.clone(), "copy".into(), rar.clone()];
    let mut groups = [(zip.clone(), "Tools".into()), (rar.clone(), "Old".into())].into();
    let mut secondary = vec![zip.clone(), rar.clone()];
    let mut hides = [("rar".into(), [(rar.clone(), "Extract here".into())].into())].into();
    for _ in 0..2 {
        migrate_leaves(&mut saved, &mut groups, &mut secondary, &mut hides);
        assert_eq!(saved, ["open", &any, "copy"]);
        assert_eq!(secondary, std::slice::from_ref(&any));
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[&any], "Tools");
        assert_eq!(hides["rar"][&any], "Extract here");
    }
    assert_ne!(
        leaf_id("", "Open in tool", "", "zip"),
        leaf_id("", "Open in tool", "", "rar")
    );
    assert_eq!(
        leaf_id("Utility", "Test", "", "zip"),
        leaf_id("Utility", "Test", "", "rar")
    );
    assert_ne!(
        leaf_id("Utility", "Test", "", "@"),
        leaf_id("Utility", "Test", "", "rar")
    );
}

#[cfg(all(windows, test))]
#[test]
fn legacy_flat_layout_keeps_only_one_open_with_entry_and_no_inline_route() {
    let mut saved = [
        "open",
        "win:inline",
        "branch:打开方式",
        "ext:Open with...",
        "more",
        "app:1",
        "source:bandizip",
    ]
    .map(str::to_owned)
    .to_vec();
    fold_windows(&mut saved);
    let once = saved.clone();
    fold_windows(&mut saved);
    assert_eq!(once, saved);
    assert_eq!(saved, ["open", "more", OPEN_AS, "app:1", "source:bandizip"]);
    let fresh = effective_order(&[], &[]);
    assert_eq!(&fresh[..2], ["open", OPEN_AS]);
    assert_eq!(fresh.iter().filter(|s| s.as_str() == OPEN_AS).count(), 1);
    assert!(!fresh.iter().any(|s| s == "win:inline"));
}
