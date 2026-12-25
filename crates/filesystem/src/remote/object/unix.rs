//! Unix 文件权限与登录账号被服务器允许的操作分别处理
use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FileRights {
    pub mode: Option<u16>,
    #[serde(skip)]
    pub(in crate::remote) ftp: Option<u8>,
}
impl FileRights {
    pub(super) fn empty(&self) -> bool {
        self.mode.is_none() && self.ftp.is_none()
    }
    pub(in crate::remote) fn from_perm(value: &str) -> Option<u8> {
        if !value.bytes().all(|c| c.is_ascii_alphabetic()) {
            return None;
        }
        let lower = value.to_ascii_lowercase();
        Some(b"cdfmpw".iter().enumerate().fold(0, |v, (i, c)| {
            v | (u8::from(lower.as_bytes().contains(c)) << i)
        }))
    }
    pub(in crate::remote) fn directory(self) -> Option<FtpAccess> {
        let v = self.ftp?;
        Some(FtpAccess {
            upload: v & 1 != 0,
            folder: v & 8 != 0,
        })
    }
    pub fn deletable(self) -> bool {
        self.ftp.is_none_or(|v| v & 2 != 0)
    }
    pub fn renamable(self) -> bool {
        self.ftp.is_none_or(|v| v & 4 != 0)
    }
    pub(in crate::remote) fn replaceable(self) -> bool {
        self.ftp.is_none_or(|v| v & 32 != 0)
    }
}

// 编辑器只修改九个普通权限位. 原有 setuid, setgid 和 sticky 位需要保留
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ModePatch {
    mask: u16,
    value: u16,
}
impl ModePatch {
    pub fn exact(bits: u16) -> Self {
        Self {
            mask: 0o777,
            value: bits & 0o777,
        }
    }
    pub fn set_bit(&mut self, bit: u16, on: bool) {
        let flag = bit & 0o777;
        self.mask |= flag;
        if on {
            self.value |= flag
        } else {
            self.value &= !flag
        }
    }
    pub fn changed(self) -> bool {
        self.mask != 0
    }
    pub fn apply(self, old: Option<u16>) -> Option<u16> {
        if old.is_none() && self.mask != 0o777 {
            return None;
        }
        Some((old.unwrap_or(0) & !self.mask) | self.value)
    }
    pub(in crate::remote) fn resolve(self, old: Option<u16>) -> io::Result<u16> {
        self.apply(old)
            .ok_or_else(|| io::ErrorKind::Unsupported.into())
    }
    pub fn flags(self, values: u16, known: u16) -> (u16, u16) {
        ((values & !self.mask) | self.value, known | self.mask)
    }
}
#[derive(Clone, Copy, Debug, Default)]
pub struct ModeChanges {
    pub files: ModePatch,
    pub folders: ModePatch,
    pub recursive: bool,
}
impl ModeChanges {
    pub(super) fn patch(self, folder: bool) -> ModePatch {
        if folder { self.folders } else { self.files }
    }
}
pub fn parse_mode(value: &str) -> Option<u16> {
    let v = value.trim();
    if !(v.len() == 3 || v.len() == 4 && v.starts_with('0'))
        || !v.bytes().all(|v| matches!(v, b'0'..=b'7'))
    {
        return None;
    }
    u16::from_str_radix(v, 8).ok()
}
pub fn mode_text(mode: u16) -> String {
    let mut text = String::with_capacity(9);
    for i in (0..3).rev() {
        let bits = mode >> (i * 3);
        text.push(if bits & 4 == 0 { '-' } else { 'r' });
        text.push(if bits & 2 == 0 { '-' } else { 'w' });
        text.push(match (mode & (0o1000 << i) != 0, bits & 1 != 0, i) {
            (false, false, _) => '-',
            (false, true, _) => 'x',
            (true, false, 0) => 'T',
            (true, true, 0) => 't',
            (true, false, _) => 'S',
            (true, true, _) => 's',
        });
    }
    text
}
impl Connection {
    pub fn supports_modes(&self) -> bool {
        self.files
            .as_ref()
            .is_some_and(|r| r.ftp.is_some() || r.secure_shell())
    }
    pub fn supply_modes(&self, prefix: &str, items: &mut [Object], p: &Progress) -> io::Result<()> {
        if !self.connected() || !safe_prefix(prefix) || !prefix.starts_with(&self.profile.prefix) {
            return Err(input());
        }
        if let Some(root) = self.files.as_ref().filter(|r| r.ftp.is_some())
            && items.iter().any(|o| o.rights.mode.is_none())
        {
            let dir = files::resolve(root, prefix)?;
            // 部分服务的 MLSD 不提供 UNIX.mode, 仅在查看权限时按目录补取一次 Unix LIST
            if let Ok(entries) = super::super::ftp::legacy_modes(&dir, p) {
                let mut by_name: std::collections::HashMap<_, _> = entries
                    .into_iter()
                    .map(|e| (e.name, (e.folder, e.bytes, e.rights.mode)))
                    .collect();
                for item in items {
                    if item.rights.mode.is_none()
                        && let Some((folder, size, mode)) = by_name.remove(&item.name)
                        && folder == item.folder
                        && (folder || size == Some(item.size))
                    {
                        item.rights.mode = mode;
                    }
                }
            }
        }
        p.check()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mode_input_round_trips_and_preserves_unedited_bits() {
        for n in 0..=0o777 {
            assert_eq!(parse_mode(&format!("{n:03o}")), Some(n));
            assert_eq!(parse_mode(&format!("{n:04o}")), Some(n));
        }
        for v in ["77", "7777", "888", "0x20", "-777", "0644x", ""] {
            assert_eq!(parse_mode(v), None)
        }
        assert_eq!(mode_text(0o755), "rwxr-xr-x");
        assert_eq!(mode_text(0o7745), "rwsr-Sr-t");
        assert_eq!(
            ModePatch::exact(0o644).resolve(Some(0o2640)).unwrap(),
            0o2644
        );
        let mut change = ModePatch::default();
        change.set_bit(0o020, true);
        assert_eq!(change.flags(0o600, 0o757), (0o620, 0o777));
        assert_eq!(change.apply(Some(0o600)), Some(0o620));
        assert_eq!(change.apply(Some(0o644)), Some(0o664));
        assert_eq!(change.apply(None), None);
        change.set_bit(0o020, false);
        assert_eq!(change.apply(Some(0o666)), Some(0o646));
    }
}
