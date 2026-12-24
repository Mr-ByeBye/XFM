//! 首选 RFC 3659 MLSD. 仅服务端不支持时解析常见 Unix 和 IIS LIST
use super::*;
use sha2::{Digest, Sha256};
use std::collections::HashSet;

fn entry(
    name: &str,
    folder: bool,
    bytes: Option<u64>,
    facts: &str,
    modified: Option<i64>,
) -> io::Result<Option<Entry>> {
    if matches!(name, "." | "..") {
        return Ok(None);
    }
    if !component(name) {
        return Err(invalid());
    }
    // 文件协议模型复用带引号的版本标识, 不把服务器提供的字符串直接用作缓存键
    let stamp = modified.unwrap_or_default();
    let version = Some(format!(
        "\"{stamp}-{}\"",
        object::hex(&Sha256::digest(facts.as_bytes()))
    ));
    Ok(Some(Entry {
        name: name.to_owned(),
        folder,
        bytes: if folder { None } else { bytes },
        version,
    }))
}

fn mlsd(line: &str) -> io::Result<Option<Entry>> {
    let (facts, name) = line.split_once(' ').ok_or_else(invalid)?;
    let (mut kind, mut bytes, mut modified) = (None, None, None);
    for fact in facts.strip_suffix(';').ok_or_else(invalid)?.split(';') {
        let (k, v) = fact.split_once('=').ok_or_else(invalid)?;
        if k.eq_ignore_ascii_case("type") {
            if kind.replace(v.to_ascii_lowercase()).is_some() {
                return Err(invalid());
            }
        } else if k.eq_ignore_ascii_case("size") {
            if bytes
                .replace(v.parse::<u64>().map_err(|_| invalid())?)
                .is_some()
            {
                return Err(invalid());
            }
        } else if k.eq_ignore_ascii_case("modify") {
            modified = chrono::NaiveDateTime::parse_from_str(v, "%Y%m%d%H%M%S%.f")
                .ok()
                .map(|t| t.and_utc().timestamp());
        }
    }
    let folder = match kind.as_deref() {
        Some("file") => false,
        Some("dir") => true,
        Some("pdir" | "cdir") => return Ok(None),
        Some(kind) if kind.starts_with("os.unix=slink") || kind.starts_with("os.unix=symlink") => {
            return Ok(None);
        }
        _ => return Err(invalid()),
    };
    entry(name, folder, bytes, facts, modified)
}

fn field<'a>(line: &mut &'a str) -> io::Result<&'a str> {
    let (first, rest) = line
        .trim_start_matches([' ', '\t'])
        .split_once([' ', '\t'])
        .ok_or_else(invalid)?;
    *line = rest;
    Ok(first)
}
fn legacy(line: &str) -> io::Result<Option<Entry>> {
    if line
        .strip_prefix("total ")
        .is_some_and(|t| t.trim().parse::<u64>().is_ok())
    {
        return Ok(None);
    }
    let mut rest = line;
    let first = field(&mut rest)?;
    let (folder, size, name) = if first.len() >= 10
        && matches!(
            first.as_bytes()[0],
            b'd' | b'-' | b'l' | b'b' | b'c' | b's' | b'p'
        ) {
        if !first.starts_with(['d', '-']) {
            return Ok(None);
        }
        // 权限, 硬链接数, 所有者, 用户组, 字节, 月, 日, 年或时间, 文件名
        for _ in 0..3 {
            field(&mut rest)?;
        }
        let size = field(&mut rest)?;
        for _ in 0..3 {
            field(&mut rest)?;
        }
        (first.starts_with('d'), size, rest)
    } else if first.as_bytes().first().is_some_and(u8::is_ascii_digit) && first.contains(['-', '/'])
    {
        let time = field(&mut rest)?;
        if !time.contains(':') {
            return Err(invalid());
        }
        let size = field(&mut rest)?;
        (
            size.eq_ignore_ascii_case("<DIR>"),
            size,
            rest.trim_start_matches([' ', '\t']),
        )
    } else {
        return Err(invalid());
    };
    let bytes = if folder {
        None
    } else {
        Some(size.parse::<u64>().map_err(|_| invalid())?)
    };
    entry(name, folder, bytes, line, None)
}

pub(super) fn parse(body: &str, facts: bool, p: &Progress) -> io::Result<Vec<Entry>> {
    let mut names = HashSet::new();
    let mut entries = Vec::new();
    for line in body.lines().filter(|line| !line.is_empty()) {
        p.check()?;
        let Some(item) = (if facts { mlsd(line) } else { legacy(line) })? else {
            continue;
        };
        if entries.len() >= MAX_ITEMS || !names.insert(item.name.clone()) {
            return Err(invalid());
        }
        entries.push(item);
    }
    Ok(entries)
}
