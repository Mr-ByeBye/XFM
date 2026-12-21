//! 缺持久 ID 的目录只允许在同一次连接内由原父项重新枚举定位.
//! 令牌仅用于比对本次枚举结果. 任何时候都不允许用它另存文件
use super::*;
use xfm_platform::PortableEntry;

const LIMIT: usize = 16384;
const DEPTH: usize = 32;

#[derive(Clone, Copy)]
pub(super) struct Parent<'a> {
    pub raw: &'a str,
    pub token: &'a str,
    pub arrival: Option<u64>,
}

pub(super) fn fallback(token: &str) -> bool {
    token.starts_with('~')
}

pub(super) fn bind(
    device: &str,
    parent: Parent<'_>,
    raw: &str,
    name: &str,
    storage: bool,
    capacity: Option<u64>,
) -> Option<String> {
    let stamp = parent.arrival?;
    let prefix = parent.token;
    let token = format!(
        "~{:016x}:{stamp}:{len}:{prefix}{id_len}:{raw}{storage}:{capacity:?}:{name}",
        object::scope(device),
        len = prefix.len(),
        id_len = raw.len()
    );
    (token.len() <= LIMIT).then_some(token)
}

fn frame(s: &str) -> Option<(&str, &str)> {
    let (len, rest) = s.split_once(':')?;
    rest.split_at_checked(len.parse().ok()?)
}

pub(super) struct Step<'a> {
    pub parent: &'a str,
    pub token: &'a str,
    pub raw: &'a str,
}

pub(super) fn chain<'a>(
    device: &str,
    arrival: Option<u64>,
    mut token: &'a str,
) -> io::Result<Vec<Step<'a>>> {
    let invalid = io::ErrorKind::InvalidInput;
    if token.len() > LIMIT {
        return Err(invalid.into());
    }
    let mut steps = Vec::new();
    while let Some(text) = token.strip_prefix('~') {
        if steps.len() >= DEPTH {
            return Err(invalid.into());
        }
        let (scope, rest) = text.split_once(':').ok_or(invalid)?;
        let (stamp, rest) = rest.split_once(':').ok_or(invalid)?;
        if u64::from_str_radix(scope, 16).ok() != Some(object::scope(device)) {
            return Err(invalid.into());
        }
        if arrival.is_none() || stamp.parse().ok() != arrival {
            return Err(io::ErrorKind::NotConnected.into());
        }
        let (parent, rest) = frame(rest).ok_or(invalid)?;
        let (raw, _) = frame(rest).ok_or(invalid)?;
        if raw == "DEVICE" || !object::valid(raw) {
            return Err(invalid.into());
        }
        steps.push(Step { parent, token, raw });
        token = parent;
    }
    if !token.is_empty() && object::decode(device, token).is_none() {
        return Err(invalid.into());
    }
    steps.reverse();
    Ok(steps)
}

pub(super) fn disambiguate(items: &mut [PortableEntry]) {
    if !items.iter().any(|e| fallback(&e.id)) {
        return;
    }
    let mut names = std::collections::HashMap::new();
    for entry in items.iter() {
        *names.entry(entry.name.clone()).or_insert(0usize) += 1;
    }
    for entry in items.iter_mut().filter(|e| fallback(&e.id)) {
        if names.get(&entry.name) != Some(&1) {
            entry.available = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ancestry_binds_connection_device_name_role_and_capacity() {
        let root = Parent {
            raw: "DEVICE",
            token: "",
            arrival: Some(45),
        };
        let a = bind("d", root, "s1", "存储", true, Some(4096)).unwrap();
        let folder = Parent {
            raw: "s1",
            token: &a,
            arrival: root.arrival,
        };
        let b = bind("d", folder, "d1", "照片:01", false, None).unwrap();
        let route = chain("d", Some(45), &b).unwrap();
        assert_eq!(route.len(), 2);
        assert_eq!(route[0].raw, "s1");
        assert_eq!(route[1].parent, a);
        assert_ne!(bind("d", root, "s1", "存储", true, None).unwrap(), a);
        assert_ne!(bind("d", folder, "d1", "照片:02", false, None).unwrap(), b);
        assert_ne!(bind("d", folder, "d1", "照片:01", true, None).unwrap(), b);
        assert!(chain("d", Some(46), &b).is_err());
        assert!(chain("d", None, &b).is_err());
        assert!(chain("other", Some(45), &b).is_err());
        assert!(chain("d", Some(45), "~bad:token").is_err());
    }
}
