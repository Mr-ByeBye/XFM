use super::{file_url, url_path};
use objc2::{
    MainThreadMarker,
    rc::{Retained, autoreleasepool},
    runtime::ProtocolObject,
};
use objc2_app_kit::{NSPasteboard, NSPerformService};
use objc2_foundation::{
    NSArray, NSData, NSDictionary, NSPropertyListReadOptions, NSPropertyListSerialization,
    NSString, NSURL,
};
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
};

pub(super) fn filenames() -> Retained<NSString> {
    NSString::from_str("NSFilenamesPboardType")
}

// 只写入调用方传入的服务粘贴板. 旧服务需要真正的文件路径数组而不是换行文本
pub(super) fn write_names(board: &NSPasteboard, urls: &[Retained<NSURL>]) -> bool {
    let names = urls
        .iter()
        .map(|url| url_path(url).to_str().map(NSString::from_str))
        .collect::<Option<Vec<_>>>();
    let Some(names) = names else { return false };
    let kind = filenames();
    let data = NSArray::from_retained_slice(&names);
    // 路径数组只包含 NSString, 为合法属性列表. 声明和写入同步完成
    unsafe {
        board.declareTypes_owner(&NSArray::from_slice(&[&*kind]), None);
        board.setPropertyList_forType(&data, &kind)
    }
}

fn string(d: &NSDictionary, key: &str) -> Option<String> {
    Some(
        d.objectForKey(&NSString::from_str(key))?
            .downcast_ref::<NSString>()?
            .to_string(),
    )
}

fn definition(d: &NSDictionary, bundle: &str) -> Option<(String, String)> {
    let get = |key| d.objectForKey(&NSString::from_str(key));
    let title = string(
        get("NSMenuItem")?.downcast_ref::<NSDictionary>()?,
        "default",
    )?;
    let types = get("NSSendTypes")?;
    let types = types.downcast_ref::<NSArray>()?;
    // 不处理需要回写, 指定宿主或文本选择的服务. 其他约束留给系统服务菜单判断
    if get("NSReturnTypes").is_some() || get("NSRestricted").is_some() {
        return None;
    }
    if let Some(ctx) = get("NSRequiredContext") {
        let dict = ctx.downcast_ref::<NSDictionary>()?;
        if dict.count() != 0
            && (dict.count() != 1 || string(dict, "NSTextContent").as_deref() != Some("FilePath"))
        {
            return None;
        }
    }
    let format = if types.containsObject(&filenames()) {
        "paths"
    } else if types.containsObject(&NSString::from_str("public.file-url")) {
        "urls"
    } else {
        return None;
    };
    if title.trim().is_empty()
        || title.contains('|')
        || title.chars().any(char::is_control)
        || bundle.is_empty()
        || !bundle
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b))
    {
        return None;
    }
    let id = format!("svc:{bundle}:{format}|{title}");
    (id.len() <= 512).then_some((title, id))
}

fn definitions(bytes: &[u8]) -> Option<Vec<(String, String)>> {
    // 不加载应用代码或启动应用. 仅解析不可变属性列表, 对象逐级检查类型
    let plist = unsafe {
        NSPropertyListSerialization::propertyListWithData_options_format_error(
            &NSData::with_bytes(bytes),
            NSPropertyListReadOptions::Immutable,
            std::ptr::null_mut(),
        )
    }
    .ok()?;
    let info = plist.downcast_ref::<NSDictionary>()?;
    let bundle = string(info, "CFBundleIdentifier")?;
    let services = info.objectForKey(&NSString::from_str("NSServices"))?;
    Some(
        services
            .downcast_ref::<NSArray>()?
            .to_vec()
            .into_iter()
            .filter_map(|s| definition(s.downcast_ref::<NSDictionary>()?, &bundle))
            .collect(),
    )
}

fn scan(root: &Path, nested: bool, found: &mut BTreeMap<String, Option<(String, PathBuf)>>) {
    let Ok(dirs) = fs::read_dir(root) else { return };
    for entry in dirs.flatten().take(1024) {
        if !entry.file_type().is_ok_and(|t| t.is_dir())
            || entry.file_name().as_encoded_bytes().starts_with(b".")
        {
            continue;
        }
        let path = entry.path();
        if !path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("app"))
        {
            if !nested {
                scan(&path, true, found);
            }
            continue;
        }
        let file = path.join("Contents/Info.plist");
        if !fs::symlink_metadata(&file).is_ok_and(|m| m.is_file() && m.len() <= 2 * 1024 * 1024) {
            continue;
        }
        let Some(rows) = autoreleasepool(|_| definitions(&fs::read(&file).ok()?)) else {
            continue;
        };
        for (name, id) in rows {
            // NSPerformService 按完整菜单路径分派, 同名不同提供者不得盲选
            found
                .entry(name)
                .and_modify(|old| {
                    if old.as_ref().map(|v| &v.0) != Some(&id) {
                        *old = None
                    }
                })
                .or_insert_with(|| Some((id, path.clone())));
        }
    }
}

pub(super) fn discover() -> Vec<(String, PathBuf)> {
    let mut found = BTreeMap::new();
    for root in ["/Applications", "/System/Applications"] {
        scan(Path::new(root), false, &mut found);
    }
    if let Some(home) = std::env::home_dir() {
        scan(&home.join("Applications"), false, &mut found);
    }
    found.into_values().flatten().take(512).collect()
}

pub(super) fn perform(id: &str, paths: &[PathBuf]) -> io::Result<()> {
    let Some((provider, name)) = id.split_once('|') else {
        return Err(io::ErrorKind::InvalidInput.into());
    };
    if MainThreadMarker::new().is_none()
        || paths.is_empty()
        || paths.iter().any(|p| !p.is_absolute())
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    autoreleasepool(|_| {
        let urls = paths
            .iter()
            .map(|p| file_url(p, false))
            .collect::<io::Result<Vec<_>>>()?;
        let board = NSPasteboard::pasteboardWithUniqueName();
        let written = if provider.ends_with(":paths") {
            write_names(&board, &urls)
        } else {
            let items = urls
                .into_iter()
                .map(ProtocolObject::from_retained)
                .collect::<Vec<_>>();
            board.writeObjects(&NSArray::from_retained_slice(&items))
        };
        let done = written && NSPerformService(&NSString::from_str(name), Some(&board));
        board.clearContents();
        if done {
            Ok(())
        } else {
            Err(io::Error::other(xfm_core::tr(
                "服务不可用, 请检查系统服务设置",
            )))
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn file_services_accept_both_types_and_exclude_text_or_return_values() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict>
        <key>CFBundleIdentifier</key><string>example.test</string>
        <key>NSServices</key><array><dict><key>NSMenuItem</key><dict><key>default</key><string>Utility/Send</string></dict>
        <key>NSRequiredContext</key><dict><key>NSTextContent</key><string>FilePath</string></dict>
        <key>NSSendTypes</key><array><string>NSFilenamesPboardType</string></array></dict></array></dict></plist>"#;
        let parse = |s: &str| definitions(s.as_bytes()).unwrap();
        assert_eq!(parse(xml)[0].1, "svc:example.test:paths|Utility/Send");
        assert_eq!(
            parse(&xml.replace("NSFilenamesPboardType", "public.file-url"))[0].1,
            "svc:example.test:urls|Utility/Send"
        );
        assert!(parse(&xml.replace("NSFilenamesPboardType", "public.text")).is_empty());
        assert!(parse(&xml.replace("NSSendTypes", "NSReturnTypes")).is_empty());
    }
    #[test]
    fn installed_file_services_have_unique_dispatch_names() {
        let ids = discover();
        let mut seen = std::collections::HashSet::new();
        if let Some((_, provider)) = ids.first() {
            let bytes = crate::icons::menu_bitmap(provider).expect("service icon");
            assert!(!bytes.is_empty() && bytes.len() < 65536);
        }
        for (id, path) in &ids {
            assert!(path.is_dir());
            assert!(seen.insert(id.split_once('|').unwrap().1));
        }
    }
}
