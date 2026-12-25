//! FTP 的写入先检查当前目录, 再发送命令并回查. 不以先删除目标的方式模拟覆盖
use super::*;

pub(super) fn writable(root: &Location) -> io::Result<()> {
    if root.ftp.is_some_and(|v| v.writable) {
        Ok(())
    } else {
        Err(io::ErrorKind::PermissionDenied.into())
    }
}

pub(super) fn list(dir: &Location, p: &Progress) -> io::Result<Vec<Entry>> {
    Ok(list_with_format(dir, p)?.0)
}

fn list_with_format(dir: &Location, p: &Progress) -> io::Result<(Vec<Entry>, bool)> {
    let (data, facts) = read_listing(dir, p)?;
    let entries = listing::parse_entries(
        std::str::from_utf8(&data).map_err(|_| invalid())?,
        facts,
        p,
        true,
    )?;
    Ok((entries, facts))
}

fn split(key: &str) -> io::Result<(&str, &str)> {
    let key = key.strip_suffix('/').unwrap_or(key);
    let (parent, name) = key.split_at(key.rfind('/').map_or(0, |i| i + 1));
    if !component(name) || name.trim() != name || name.contains(['*', '?']) {
        return Err(invalid());
    }
    Ok((parent, name))
}

// 每次写入都从连接根目录逐层确认父目录. 旧列表中的文件夹可能已被替换为链接
fn parent<'a>(root: &Location, key: &'a str, p: &Progress) -> io::Result<(Location, &'a str)> {
    writable(root)?;
    let (base, name) = split(key)?;
    let mut dir = root.clone();
    for part in base.split_terminator('/') {
        p.check()?;
        let rows = list(&dir, p)?;
        dir = dir.child(directory(&rows, part)?)?;
    }
    Ok((dir, name))
}

fn directory<'a>(rows: &'a [Entry], name: &str) -> io::Result<&'a Entry> {
    target(rows, name)?
        .filter(|row| row.folder && row.version.is_some())
        .ok_or_else(invalid)
}

pub(super) fn check_folder(
    root: &Location,
    folder: &object::Object,
    p: &Progress,
) -> io::Result<()> {
    let (key, tag) = folder.identity();
    let (dir, name) = parent(root, key, p)?;
    validate(&list(&dir, p)?, name, true, tag.ok_or_else(invalid)?)?;
    Ok(())
}

fn target<'a>(rows: &'a [Entry], name: &str) -> io::Result<Option<&'a Entry>> {
    if let Some(item) = rows.iter().find(|v| v.name == name) {
        return Ok(Some(item));
    }
    // 不假定远端区分大小写, 名称不完全一致时不尝试替换
    let folded = name.to_lowercase();
    if rows.iter().any(|v| v.name.to_lowercase() == folded) {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    Ok(None)
}

fn validate<'a>(rows: &'a [Entry], name: &str, dir: bool, tag: &str) -> io::Result<&'a Entry> {
    target(rows, name)?
        .filter(|v| v.folder == dir && !tag.is_empty() && v.version.as_deref() == Some(tag))
        .ok_or_else(invalid)
}

fn absent(rows: &[Entry], name: &str) -> io::Result<()> {
    if target(rows, name)?.is_some() {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    Ok(())
}

fn reply(code: [u8; 3]) -> io::Error {
    match &code {
        b"530" | b"532" | b"550" | b"553" => io::ErrorKind::PermissionDenied.into(),
        b"452" | b"552" => io::ErrorKind::StorageFull.into(),
        b"500" | b"501" | b"502" | b"504" => io::ErrorKind::Unsupported.into(),
        _ => io::ErrorKind::ConnectionAborted.into(),
    }
}

fn quote(cfg: &mut String, verb: &str, name: &str) -> io::Result<()> {
    if !component(name) || name.trim() != name {
        return Err(invalid());
    }
    cfg.push_str("quote = \"");
    cfg.push_str(verb);
    cfg.push(' ');
    cfg.push_str(&name.replace('"', "\\\""));
    cfg.push_str("\"\n");
    Ok(())
}

// --quote 在 curl 切换目录前运行, 从登录目录逐级 CWD. 改名两条命令必须在同一控制连接执行
fn control(loc: &Location, ops: &[(&str, &str)], p: &Progress) -> io::Result<()> {
    writable(loc)?;
    let mut cfg = curl::config(&loc.auth);
    for part in loc.url.path().split('/').filter(|part| !part.is_empty()) {
        quote(&mut cfg, "CWD", &text(part)?)?;
    }
    for &(verb, name) in ops {
        quote(&mut cfg, verb, name)?;
    }
    let mut base = loc.clone();
    base.url.set_path("/");
    let mut cmd = command(&base, Request::Control)?;
    p.run(&mut cmd, Completion::Curl, move |mut input, mut output| {
        input.write_all(cfg.as_bytes())?;
        drop(input);
        let code = curl::stream(&mut output, &mut io::sink(), false, 64 * 1024, p)?;
        match &code {
            b"250" | b"257" | b"200" => Ok(()),
            _ => Err(reply(code)),
        }
    })
}

// LIST 可能隐藏点文件. 传输前和最终改名时都要检查目标, 避免可预知的失败留下临时文件
fn destination(rows: &[Entry], facts: bool, name: &str, replace: Option<&str>) -> io::Result<()> {
    if let Some(tag) = replace {
        let item = validate(rows, name, false, tag)?;
        if !item.rights.replaceable() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(())
    } else if !facts && name.starts_with('.') {
        Err(io::ErrorKind::Unsupported.into())
    } else {
        absent(rows, name)
    }
}

pub(super) fn upload(
    root: &Location,
    upload: Upload<'_>,
    mut file: File,
    size: u64,
    p: &Progress,
) -> io::Result<String> {
    let key = upload.temp;
    let (dir, name) = parent(root, key, p)?;
    let (base, new) = split(upload.target)?;
    if base != split(key)?.0 || new == name || upload.target.ends_with('/') {
        return Err(invalid());
    }
    if key.ends_with('/') || file.metadata()?.len() != size {
        return Err(invalid());
    }
    let (rows, facts) = list_with_format(&dir, p)?;
    absent(&rows, name)?;
    destination(&rows, facts, new, upload.replace)?;
    drop(rows);
    let mut cmd = command(&resolve(root, key)?, Request::Upload)?;
    p.run(&mut cmd, Completion::Curl, move |mut input, mut output| {
        let mut sent = 0;
        let mut buf = vec![0; BLOCK];
        let transfer = (|| -> io::Result<()> {
            while sent < size {
                p.check()?;
                let n = file.read(&mut buf[..(size - sent).min(BLOCK as u64) as usize])?;
                if n == 0 {
                    return Err(io::ErrorKind::UnexpectedEof.into());
                }
                input.write_all(&buf[..n])?;
                sent += n as u64;
                p.advance(sent);
            }
            Ok(())
        })();
        drop(input);
        let code = curl::stream(&mut output, &mut io::sink(), false, 1024, p)?;
        if !matches!(&code, b"226" | b"250") {
            return Err(reply(code));
        }
        transfer
    })?;
    let rows = list(&dir, p)?;
    target(&rows, name)?
        .filter(|e| !e.folder && e.bytes == Some(size))
        .and_then(|e| e.version.clone())
        .ok_or_else(invalid)
}

pub(super) fn mkdir(root: &Location, key: &str, p: &Progress) -> io::Result<()> {
    let (dir, name) = parent(root, key, p)?;
    if !key.ends_with('/') {
        return Err(invalid());
    }
    absent(&list(&dir, p)?, name)?;
    control(&dir, &[("MKD", name)], p)?;
    target(&list(&dir, p)?, name)?
        .filter(|e| e.folder)
        .ok_or_else(invalid)?;
    Ok(())
}

pub(super) fn rename(
    root: &Location,
    from: &str,
    to: &str,
    tag: &str,
    size: Option<u64>,
    replace: Option<&str>,
    p: &Progress,
) -> io::Result<()> {
    let (dir, name) = parent(root, from, p)?;
    let (dest, new) = split(to)?;
    let folder = from.ends_with('/');
    if dest != split(from)?.0 || name == new || folder != to.ends_with('/') {
        return Err(invalid());
    }
    let (rows, facts) = list_with_format(&dir, p)?;
    let old = validate(&rows, name, folder, tag)?;
    if size.is_some() && old.bytes != size {
        return Err(invalid());
    }
    if replace.is_some() && (folder || size.is_none()) {
        return Err(invalid());
    }
    destination(&rows, facts, new, replace)?;
    control(&dir, &[("RNFR", name), ("RNTO", new)], p)?;
    let after = list(&dir, p)?;
    absent(&after, name)?;
    target(&after, new)?
        .filter(|v| v.folder == folder && v.bytes == old.bytes)
        .ok_or_else(invalid)?;
    Ok(())
}

pub(super) fn remove(root: &Location, key: &str, tag: &str, p: &Progress) -> io::Result<()> {
    let (dir, name) = parent(root, key, p)?;
    let folder = key.ends_with('/');
    let rows = list(&dir, p)?;
    let item = validate(&rows, name, folder, tag)?;
    if folder && !list(&dir.child(item)?, p)?.is_empty() {
        return Err(io::ErrorKind::DirectoryNotEmpty.into());
    }
    control(&dir, &[(if folder { "RMD" } else { "DELE" }, name)], p)?;
    absent(&list(&dir, p)?, name)
}

// SITE CHMOD 是可选扩展, 应答成功但服务端不回报模式时单独计为未核实
pub(super) fn chmod(
    root: &Location,
    item: &object::Object,
    patch: object::ModePatch,
    p: &Progress,
) -> io::Result<bool> {
    let (key, tag) = item.identity();
    let (dir, name) = parent(root, key, p)?;
    let inspect = |before: bool| -> io::Result<Option<u16>> {
        let rows = list(&dir, p)?;
        let row = if before {
            validate(&rows, name, item.folder, tag.ok_or_else(invalid)?)?
        } else {
            target(&rows, name)?
                .filter(|e| e.folder == item.folder && e.version.is_some())
                .ok_or_else(invalid)?
        };
        if !item.folder && row.bytes != Some(item.size) {
            return Err(invalid());
        }
        if row.rights.mode.is_some() {
            return Ok(row.rights.mode);
        }
        let entries = match legacy_modes(&dir, p) {
            Ok(rows) => rows,
            Err(e) if e.kind() == io::ErrorKind::Unsupported => return Ok(None),
            Err(e) => return Err(e),
        };
        p.check()?;
        let Some(e) = target(&entries, name)? else {
            return Ok(None);
        };
        if e.folder != row.folder || e.bytes != row.bytes || e.version.is_none() {
            return Err(invalid());
        }
        Ok(e.rights.mode)
    };
    let old = inspect(true)?;
    if item.rights.mode.is_some() && old != item.rights.mode {
        return Err(invalid());
    }
    let mode = patch.resolve(old)?;
    if Some(mode) == old {
        return Ok(true);
    }
    p.check()?;
    control(&dir, &[(&format!("SITE CHMOD {mode:03o}"), name)], p)?;
    match inspect(false)? {
        Some(actual) if actual == mode => Ok(true),
        None => Ok(false),
        _ => Err(invalid()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_names_require_a_complete_listing_before_upload() {
        assert_eq!(
            destination(&[], false, ".env", None).unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
        assert!(destination(&[], true, ".env", None).is_ok());
        assert!(destination(&[], false, "file", None).is_ok());
        assert!(destination(&[], true, "file", Some("old")).is_err());
    }

    #[test]
    fn only_known_directories_can_be_write_parents() {
        let rows = listing::parse_entries(
            "type=dir; safe\ntype=OS.unix=slink; link\ntype=file;size=1; file",
            true,
            &Progress::default(),
            true,
        )
        .unwrap();
        assert_eq!(directory(&rows, "safe").unwrap().name, "safe");
        for name in ["file", "link", "gone", "SAFE", ""] {
            assert!(directory(&rows, name).is_err());
        }
    }

    #[test]
    fn ftp_commands_keep_names_in_one_argument() {
        let mut cfg = String::new();
        quote(&mut cfg, "CWD", "A \"B\"").unwrap();
        assert_eq!(cfg, "quote = \"CWD A \\\"B\\\"\"\n");
        for name in [
            "x\r\nDELE other",
            "x\n",
            "../base",
            "..",
            "a\\b",
            "a/b",
            "\tbad",
        ] {
            assert!(quote(&mut cfg, "RNTO", name).is_err());
        }
        assert_eq!(split("dir/[01] 图.png").unwrap(), ("dir/", "[01] 图.png"));
        assert!(split("dir/*").is_err());
    }

    #[test]
    fn ftp_unlisted_links_block_replacement_and_stale_tags_fail() {
        for (data, facts) in [
            ("type=OS.unix=slink; link", true),
            ("lrwxrwxrwx 1 u grp 0 Feb 12 2026 link -> other", false),
        ] {
            let rows = listing::parse_entries(data, facts, &Progress::default(), true).unwrap();
            assert!(absent(&rows, "link").is_err());
            assert!(absent(&rows, "LINK").is_err());
            assert!(validate(&rows, "link", false, "any").is_err());
        }
        let rows = listing::parse("type=file;size=2; a", true, &Progress::default()).unwrap();
        let tag = rows[0].version.as_deref().unwrap();
        assert!(validate(&rows, "a", false, tag).is_ok());
        assert!(validate(&rows, "a", false, "old").is_err());
        assert!(validate(&rows, "a", true, tag).is_err());
    }
}
