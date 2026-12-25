//! 和传输任务共享临时清单, 进度与取消. 先枚举后修改, 子项先于父目录
use super::*;
impl Connection {
    pub fn change_modes(
        &self,
        prefix: &str,
        items: Vec<Object>,
        changes: ModeChanges,
        m: &Meter,
    ) -> io::Result<u64> {
        if !self.supports_modes() || self.is_read_only() || !self.connected() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        if items.is_empty()
            || !safe_prefix(prefix)
            || !prefix.starts_with(&self.profile.prefix)
            || !(changes.files.changed() || changes.folders.changed())
        {
            return Err(input());
        }
        let mut names = HashSet::new();
        for item in &items {
            if !names.insert(item.name.as_str())
                || !component(&item.name)
                || item.key
                    != format!(
                        "{prefix}{}{}",
                        item.name,
                        if item.folder { "/" } else { "" }
                    )
            {
                return Err(input());
            }
        }
        let p = &m.signal;
        self.with_files(p, |s| {
            let mut sheet = Sheet::new()?;
            let mut stack: Vec<_> = items.into_iter().map(|v| (v, false)).collect();
            while let Some((item, seen)) = stack.pop() {
                p.check()?;
                if !self.connected() {
                    return Err(io::ErrorKind::Interrupted.into());
                }
                if item.owner != self.profile.id
                    || item.key.len() > 1024
                    || item
                        .etag
                        .as_deref()
                        .is_none_or(|s| s.starts_with("missing:"))
                {
                    return Err(invalid());
                }
                if changes.recursive && item.folder && !seen {
                    let children = files::objects(self, &item.key, s.mode_children(&item, p)?)?;
                    if stack.len().saturating_add(children.len()) > super::super::super::MAX_ITEMS {
                        return Err(io::ErrorKind::FileTooLarge.into());
                    }
                    stack.push((item, true));
                    stack.extend(children.into_iter().map(|v| (v, false)));
                } else if changes.patch(item.folder).changed() {
                    sheet.push(&Step::Mode(item), None)?;
                    m.counters.found.store(sheet.count, Ordering::Relaxed);
                }
            }
            let count = sheet.count;
            let mut readback = sheet.reader()?;
            let mut unknown = 0;
            for _ in 0..count {
                p.check()?;
                if !self.connected() {
                    return Err(io::ErrorKind::Interrupted.into());
                }
                let Step::Mode(item) = read(&mut readback)? else {
                    return Err(invalid());
                };
                if !s.chmod(&item, changes.patch(item.folder), p)? {
                    unknown += 1
                }
                m.counters.done.fetch_add(1, Ordering::Relaxed);
            }
            Ok(unknown)
        })
    }
}
