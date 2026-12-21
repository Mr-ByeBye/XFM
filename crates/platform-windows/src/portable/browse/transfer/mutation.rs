use super::*;
use windows::{
    Win32::System::{Com::StructuredStorage::PROPVARIANT, Variant::VT_ERROR},
    core::HRESULT,
};

/// 仅当前 STA,当前写入会话,一个目录. 限制批量大小和时间, 只供新建时检查重名.
pub(super) struct Names {
    raw: String,
    at: Instant,
    remaining: u8,
    seen: HashSet<String>,
}
impl Names {
    pub(super) fn new(raw: &str, entries: &[PortableEntry]) -> Self {
        Self {
            raw: raw.into(),
            at: Instant::now(),
            remaining: 32,
            seen: entries.iter().map(|e| e.name.to_lowercase()).collect(),
        }
    }
    fn valid(&self, raw: &str) -> bool {
        self.raw == raw && self.remaining > 0 && self.at.elapsed() < Duration::from_secs(1)
    }
    fn reserve(&mut self, name: &str) -> io::Result<()> {
        if !self.seen.insert(name.to_lowercase()) {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        self.remaining -= 1;
        Ok(())
    }
}
fn outcome(results: Option<IPortableDevicePropVariantCollection>) -> io::Result<()> {
    let results = results.ok_or(io::ErrorKind::InvalidData)?;
    let mut value = PROPVARIANT::default();
    // 每次只提交一个 ID, 必须检查对应的 VT_ERROR, 包括 COM 返回 S_FALSE 的情况.
    unsafe {
        results.GetAt(0, &raw mut value)?;
        if value.Anonymous.Anonymous.vt != VT_ERROR {
            return Err(io::ErrorKind::InvalidData.into());
        }
        HRESULT(value.Anonymous.Anonymous.Anonymous.scode).ok()?;
    }
    Ok(())
}
impl Transfer {
    pub(super) fn reserve(&self, raw: &str, parent: &str, name: &str) -> io::Result<()> {
        if !self.names.borrow().as_ref().is_some_and(|n| n.valid(raw)) {
            let entries = self.session.list(&self.request, raw, parent)?;
            self.names.replace(Some(Names::new(raw, &entries)));
        }
        self.names
            .borrow_mut()
            .as_mut()
            .ok_or(io::ErrorKind::InvalidData)?
            .reserve(name)
    }
    fn edit(&self) -> io::Result<()> {
        if !self.write {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        self.names.take();
        self.check()
    }
    pub(super) fn identify(&self, parent: &str, item: &PortableEntry) -> io::Result<String> {
        self.check()?;
        if parent.is_empty()
            || !item.available
            || item.capacity.is_some()
            || route::fallback(&item.id)
        {
            return Err(io::ErrorKind::Unsupported.into());
        }
        let raw = self.session.folder(&self.request, parent)?;
        let (id, actual) = self.session.resolve(&item.id)?;
        let values = self.session.values(&id)?;
        if raw == "DEVICE"
            || metadata::text(&values, &WPD_OBJECT_PARENT_ID).as_deref() != Some(&raw)
            || actual.name != item.name
            || actual.folder != item.folder
            || actual.bytes != item.bytes
            || (!item.folder && actual.modified != item.modified)
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(id)
    }
    pub(super) fn placement(&self, item: &PortableEntry, parent: &str) -> io::Result<()> {
        if !item.folder {
            return Ok(());
        }
        let (id, _) = self.session.resolve(&item.id)?;
        let mut current = self.session.folder(&self.request, parent)?;
        for _ in 0..256 {
            self.request.check()?;
            if current == id {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            if current == "DEVICE" {
                return Ok(());
            }
            current = metadata::text(&self.session.values(&current)?, &WPD_OBJECT_PARENT_ID)
                .ok_or(io::ErrorKind::NotFound)?;
        }
        Err(io::ErrorKind::InvalidInput.into())
    }
    pub(super) fn erase(&self, parent: &str, item: &PortableEntry) -> io::Result<()> {
        self.edit()?;
        let id = self.identify(parent, item)?;
        if item.folder && !self.children(&item.id)?.is_empty() {
            return Err(io::ErrorKind::DirectoryNotEmpty.into());
        }
        let list = object::single(&id)?;
        let mut result = None;
        self.request.check()?;
        // 只删除已核对的单项, 即使目录刚新增了子项也不得让驱动递归删除.
        unsafe {
            self.session.content.Delete(
                PORTABLE_DEVICE_DELETE_NO_RECURSION.0 as u32,
                &list,
                &mut result,
            )?;
        }
        outcome(result)
    }
    pub(super) fn rename_object(
        &self,
        parent: &str,
        item: &PortableEntry,
        name: &str,
    ) -> io::Result<()> {
        self.edit()?;
        if name.is_empty() || name.contains(['/', '\\', ':', '\0']) || matches!(name, "." | "..") {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        if self
            .children(parent)?
            .iter()
            .any(|e| e.id != item.id && e.name.to_lowercase() == name.to_lowercase())
        {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        let id = self.identify(parent, item)?;
        // 两个属性值均来自同一个已校验的组件. 部分驱动只支持原始文件名, 必须回读.
        unsafe {
            let values: IPortableDeviceValues =
                CoCreateInstance(&PortableDeviceValues, None, CLSCTX_INPROC_SERVER)?;
            values.SetStringValue(&WPD_OBJECT_ORIGINAL_FILE_NAME, &HSTRING::from(name))?;
            values.SetStringValue(&WPD_OBJECT_NAME, &HSTRING::from(name))?;
            let result = self
                .session
                .properties
                .SetValues(&HSTRING::from(&id), &values)?;
            let actual = self.session.values(&id)?;
            if metadata::text(&actual, &WPD_OBJECT_ORIGINAL_FILE_NAME)
                .or_else(|| metadata::text(&actual, &WPD_OBJECT_NAME))
                .as_deref()
                != Some(name)
            {
                if let Ok(status) = result.GetErrorValue(&WPD_OBJECT_ORIGINAL_FILE_NAME) {
                    status.ok()?
                }
                return Err(io::ErrorKind::InvalidData.into());
            }
        }
        Ok(())
    }
    pub(super) fn move_object(
        &self,
        parent: &str,
        item: &PortableEntry,
        dest: &str,
    ) -> io::Result<bool> {
        self.edit()?;
        self.placement(item, dest)?;
        // 在调用 Move 之前判断是否支持. 失败后不能假定设备没有部分执行.
        let supported = unsafe {
            let cmds = self
                .session
                ._handle
                .0
                .Capabilities()?
                .GetSupportedCommands()?;
            let mut n = 0;
            cmds.GetCount(&raw mut n)?;
            let mut found = false;
            for i in 0..n.min(65536) {
                let mut key = Default::default();
                cmds.GetAt(i, &raw mut key)?;
                if key == WPD_COMMAND_OBJECT_MANAGEMENT_MOVE_OBJECTS {
                    found = true;
                    break;
                }
            }
            found
        };
        if !supported {
            return Ok(false);
        }
        if self
            .children(dest)?
            .iter()
            .any(|e| e.name.to_lowercase() == item.name.to_lowercase())
        {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        let target = self.session.folder(&self.request, dest)?;
        let id = self.identify(parent, item)?;
        let list = object::single(&id)?;
        let mut results = None;
        self.request.check()?;
        // 只有此 STA 使用 list 与 results, 输出接口由 windows-rs 回收.
        unsafe {
            self.session
                .content
                .Move(&list, &HSTRING::from(target), &mut results)?;
        }
        outcome(results)?;
        if !self
            .children(dest)?
            .iter()
            .any(|e| e.name == item.name && e.bytes == item.bytes && e.folder == item.folder)
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn batch_metadata_reads() {
        let entry = |n: usize| PortableEntry {
            id: n.to_string(),
            name: format!("{n}.jpg"),
            available: true,
            folder: false,
            bytes: Some(1),
            modified: None,
            capacity: None,
            free: None,
        };
        let mut folder: Vec<_> = (0..1000).map(entry).collect();
        let mut names = Names::new("a", &folder);
        let mut reads = folder.len();
        let mut baseline = reads;
        for i in 1000..1200 {
            baseline += folder.len();
            // 模拟同一秒内完成的批次, 排除测试机调度延迟.
            names.at = Instant::now();
            if !names.valid("a") {
                names = Names::new("a", &folder);
                reads += folder.len();
            }
            let e = entry(i);
            names.reserve(&e.name).unwrap();
            folder.push(e);
        }
        assert_eq!((baseline, reads), (220900, 7672));
    }
    #[test]
    fn directory_budget_and_conflicts() {
        let mut names = Names::new("a", &[]);
        assert!(!names.valid("b"));
        names.reserve("IMG.jpg").unwrap();
        assert!(names.reserve("img.jpg").is_err());
        for i in 1..32 {
            names.reserve(&i.to_string()).unwrap()
        }
        assert!(!names.valid("a"));
    }
}
