//! Bandizip 在菜单标题中插入目标文件名, 但不提供稳定的命令动词.
//! 只识别完整的直接压缩命令, 不用文件名替换或通配符猜测其他操作.

/// 输入为已去掉 Shell 助记符的标题. 设置和历史只保留模板, 执行时使用原始菜单行.
pub fn archive_template(label: &str) -> Option<&'static str> {
    let rest = if let Some(rest) = label
        .strip_prefix("压缩为")
        .or_else(|| label.strip_prefix("壓縮為"))
    {
        rest.trim_start()
    } else if let Some(rest) = label.strip_prefix("Compress to ") {
        rest
    } else {
        label.strip_suffix("に圧縮")?.trim_end()
    };
    let mut quoted = rest.chars();
    let close = match quoted.next()? {
        '"' => '"',
        '\u{201c}' => '\u{201d}',
        '\u{300c}' => '\u{300d}',
        _ => return None,
    };
    let file = quoted.as_str().strip_suffix(close)?;
    let (stem, ext) = file.rsplit_once('.')?;
    if stem.trim().is_empty()
        || stem.contains([
            '/', '\\', ':', '"', '\u{201c}', '\u{201d}', '\u{300c}', '\u{300d}',
        ])
        || stem.chars().any(char::is_control)
    {
        return None;
    }
    if ext.eq_ignore_ascii_case("zip") {
        Some("压缩为\"文件名.zip\"")
    } else if ext.eq_ignore_ascii_case("7z") {
        Some("压缩为\"文件名.7z\"")
    } else {
        None
    }
}

/// 设置和实际弹出的一级菜单共用同一套动词筛选, 删除一律经过 XFM.
pub fn show_shell_command(verb: &str, drive: bool, count: usize) -> bool {
    if drive {
        !matches!(
            verb,
            "open" | "opennewtab" | "cut" | "delete" | "permanentdelete" | "rename"
        )
    } else {
        !(matches!(
            verb,
            "copy"
                | "cut"
                | "paste"
                | "delete"
                | "permanentdelete"
                | "rename"
                | "refresh"
                | "copyaspath"
        ) || (count == 1 && verb == "open")
            || (count > 0 && verb == "properties"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::menu_label_key as key;

    #[test]
    fn archive_format_and_filename_do_not_identify_a_provider() {
        use crate::PinnedHandler;
        for label in [
            "压缩为\"文件名.zip\"",
            "压缩为\"文件名.7z\"",
            "Compress to \"Bandizip.zip\"",
            "Compress to \"7-Zip.7z\"",
            "壓縮為\"WinRAR.zip\"",
            "Add to \"WinRAR.zip\"",
            "Extract to \"Bandizip\"",
            "Extract to 7-Zip.exe",
            "WinRAR_Beta",
            "7-Zip / WinRAR",
            "Bandizip / 7-Zip",
        ] {
            assert_eq!(PinnedHandler::for_label(label), None);
        }
    }

    #[test]
    fn archive_keys_ignore_only_the_destination() {
        let zip = key("压缩为\u{201c}Test-01 (2).&zip\u{201d}");
        assert_eq!(zip, "压缩为\"文件名.zip\"");
        for other in [
            "压缩为\u{201c}项目&&版本.1.zip\u{201d}",
            "壓縮為\u{300c}資料夾.zip\u{300d}",
            "Compress to \"Folder.zip\"",
            "\"Data.zip\" に圧縮",
        ] {
            assert_eq!(zip, key(other));
        }
        let seven = key("压缩为\u{201c}sample.7z\u{201d}");
        assert_eq!(seven, key("Compress to \"Test-01 (3).7z\""));
        assert_ne!(zip, seven);
        assert_eq!(key(&zip), zip);
    }

    #[test]
    fn unrelated_commands_are_never_archive_shortcuts() {
        for label in [
            "压缩为\"data.zip\"并删除",
            "压缩为独立的\"data.zip\"",
            "Compress to \"data.zip\" and email",
            "Add to \"data.zip\"",
            "压缩为\"a.zip\"并删除\"b.zip\"",
            "压缩为\".7z\"",
            "解压到 data\\",
            "压缩为\"foo.zip.exe\"",
            "压缩为\"目录/name.zip\"",
        ] {
            assert_eq!(archive_template(label), None);
            assert_ne!(key(label), key("压缩为\"name.zip\""));
        }
    }
}
