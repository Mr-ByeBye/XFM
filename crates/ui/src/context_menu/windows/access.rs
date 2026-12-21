use super::Row;

pub(super) fn builtin(id: &str) -> Option<char> {
    Some(match id {
        "open" => 'O',
        "tab" => 'T',
        "other" => 'W',
        "reveal" => 'L',
        "cut" => 'X',
        "copy" => 'C',
        "paste" => 'V',
        "rename" => 'M',
        "delete" => 'D',
        "batch" => 'B',
        "folder" => 'N',
        "create" => 'F',
        "sort" => 'S',
        "view" => 'I',
        "refresh" => 'E',
        "path" => 'P',
        "name" => 'A',
        "favorite" => 'H',
        "collect" => 'J',
        "pin" => 'U',
        "color" => 'K',
        "transfer" => 'G',
        "terminal" => 'Q',
        "more" => 'Z',
        "native" => 'Y',
        "properties" => 'R',
        _ => return None,
    })
}

pub(super) fn native(label: &str) -> Option<char> {
    let mut it = label.split('\t').next()?.chars();
    while let Some(c) = it.next() {
        if c == '&' {
            let k = it.next()?;
            if k.is_ascii_alphanumeric() {
                return Some(k.to_ascii_uppercase());
            }
        }
    }
    None
}

// 先保留显式助记符, 再给同层剩余行分配空闲键. 扩展异步补入时不改变内置键.
pub(super) fn assign(rows: &mut [Row], existing: &[Row]) {
    let mut used = [false; 128];
    for k in existing.iter().filter_map(|r| r.access) {
        used[k as usize] = true;
    }
    for row in rows.iter_mut() {
        if let Some(k) = row.access
            && std::mem::replace(&mut used[k as usize], true)
        {
            row.access = None;
        }
    }
    for r in rows {
        if r.line() || r.access.is_some() {
            continue;
        }
        r.access = r
            .label
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .map(|c| c.to_ascii_uppercase())
            .chain('1'..='9')
            .chain(['0'])
            .chain('A'..='Z')
            .find(|&c| !used[c as usize]);
        if let Some(c) = r.access {
            used[c as usize] = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::Action;
    use super::*;
    #[test]
    fn shell_access_keys_respect_escapes_and_existing_rows() {
        assert_eq!(native("R&&D (&t)\tAlt+N"), Some('T'));
        assert_eq!(native("A && B"), None);
        let mut reserved = Row::new("打开", Action::Open);
        reserved.access = builtin("open");
        let mut rows = [
            Row::new("打开", Action::Open),
            Row::separator(),
            Row::new("Other", Action::Open),
        ];
        rows[0].access = native("打开(&O)");
        rows[2].access = native("&Other");
        assign(&mut rows, &[reserved]);
        assert_eq!(rows[0].access, Some('1'));
        assert_eq!(rows[1].access, None);
        assert_eq!(rows[2].access, Some('T'));
    }
}
