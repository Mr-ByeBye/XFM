use super::builtin::DEFAULT;
use std::collections::HashSet;
use xfm_core::tr;
use xfm_platform::menu_label_key as key;

pub(crate) const LIMIT: usize = 512;

#[cfg(windows)]
const SOURCES: &[(&str, &str, xfm_platform::PinnedHandler)] = &[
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

pub(crate) fn order(saved: &[String]) -> Vec<String> {
    if saved.is_empty() {
        return DEFAULT.iter().map(|r| r.0.to_owned()).collect();
    }
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    #[cfg(windows)]
    let mut extensions = HashSet::new();
    for id in saved.iter().take(LIMIT) {
        #[cfg(windows)]
        if id == "win:inline" || source_handler(id).is_some() {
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
    for &(id, ..) in DEFAULT {
        if id != "|" && seen.insert(id.into()) {
            result.push(id.into())
        }
    }
    result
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

pub(crate) fn title(id: &str) -> String {
    #[cfg(windows)]
    {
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
