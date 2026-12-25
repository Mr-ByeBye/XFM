use super::*;
use crate::remote::object::files::{Session, Upload, resolve};

struct Ssh<'a, W, R> {
    root: &'a Location,
    c: Channel<W, R>,
}
pub(in crate::remote) fn session<T: Send>(
    root: &Location,
    p: &Progress,
    f: impl FnOnce(&mut dyn Session) -> io::Result<T> + Send,
) -> io::Result<T> {
    p.run(
        &mut command(root)?.cmd,
        Completion::SftpClose,
        move |input, output| {
            let mut c = Channel {
                input,
                output,
                serial: 2,
            };
            c.request(1, &[], 2)?;
            f(&mut Ssh { root, c })
        },
    )
}
impl<W: Write, R: Read> Ssh<'_, W, R> {
    fn path(&mut self, key: &str, p: &Progress) -> io::Result<String> {
        p.check()?;
        p.activity.fetch_add(1, Ordering::Relaxed);
        let raw = text(resolve(self.root, key)?.url.path())?;
        let path = raw
            .strip_suffix('/')
            .filter(|v| !v.is_empty())
            .unwrap_or(&raw);
        // 不能让递归操作穿过被替换为链接的父目录
        for (i, _) in path.match_indices('/').skip(1) {
            p.check()?;
            if self.stat(&path[..i])?.1 & 0o170000 != 0o040000 {
                return Err(invalid());
            }
        }
        Ok(path.into())
    }
    fn stat(&mut self, path: &str) -> io::Result<(Option<u64>, u32, Option<u32>)> {
        let data = self
            .c
            .request(7, &field(path.as_bytes()), 105)?
            .ok_or_else(invalid)?;
        attrs(&mut data.as_slice())
    }
    fn verify(&mut self, key: &str, tag: &str, p: &Progress) -> io::Result<String> {
        self.verified_mode(key, tag, p).map(|(path, _)| path)
    }
    fn verified_mode(&mut self, key: &str, tag: &str, p: &Progress) -> io::Result<(String, u16)> {
        let path = self.path(key, p)?;
        let (bytes, mode, mtime) = self.stat(&path)?;
        if mode & 0o170000
            != if key.is_empty() || key.ends_with('/') {
                0o040000
            } else {
                0o100000
            }
            || !tag.is_empty()
                && !tag.starts_with("missing:")
                && !mtime.is_some_and(|n| tag == format!("\"{n}-{}\"", bytes.unwrap_or(0)))
        {
            return Err(invalid());
        }
        Ok((path, (mode & 0o7777) as u16))
    }
    fn absent(&mut self, key: &str, p: &Progress) -> io::Result<String> {
        let path = self.path(key, p)?;
        match self.stat(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(path),
            Err(e) => Err(e),
            Ok(_) => Err(io::ErrorKind::AlreadyExists.into()),
        }
    }
}
impl<W: Write, R: Read> Session for Ssh<'_, W, R> {
    fn list(&mut self, key: &str, p: &Progress) -> io::Result<Vec<Entry>> {
        let path = self.verify(key, "", p)?;
        self.c.files(
            path.as_bytes(),
            &Progress {
                activity: p.activity.clone(),
                cancelled: p.cancelled.clone(),
                ..Default::default()
            },
            false,
        )
    }
    fn get(
        &mut self,
        key: &str,
        tag: &str,
        size: u64,
        mut out: &mut (dyn Write + Send),
        p: &Progress,
    ) -> io::Result<()> {
        let path = self.verify(key, tag, p)?;
        self.c.download(path.as_bytes(), &mut out, Some(size), p)?;
        self.verify(key, tag, p)?;
        Ok(())
    }
    fn mode_children(&mut self, folder: &object::Object, p: &Progress) -> io::Result<Vec<Entry>> {
        let (path, tag) = folder.identity();
        let path = self.verify(path, tag.ok_or_else(invalid)?, p)?;
        self.c.files(path.as_bytes(), p, true)
    }
    fn chmod(
        &mut self,
        o: &object::Object,
        patch: object::ModePatch,
        p: &Progress,
    ) -> io::Result<bool> {
        let (key, tag) = o.identity();
        let tag = tag.ok_or_else(invalid)?;
        let (path, old) = self.verified_mode(key, tag, p)?;
        if o.rights.mode != Some(old) {
            return Err(invalid());
        }
        let new = patch.resolve(Some(old))?;
        if old != new {
            p.check()?;
            // v3 SETSTAT 只写 ATTR_PERMISSIONS, 不能附带长度, 所有者或时间戳
            let mut packet = field(path.as_bytes());
            packet.extend(4u32.to_be_bytes());
            packet.extend(u32::from(new).to_be_bytes());
            self.c.request(9, &packet, 101)?;
            if self.verified_mode(key, tag, p)?.1 != new {
                return Err(invalid());
            }
        }
        Ok(true)
    }
    fn check_uploaded(&mut self, key: &str, size: Option<u64>, p: &Progress) -> io::Result<()> {
        let path = self.path(key, p)?;
        let (bytes, mode, _) = self.stat(&path)?;
        match size {
            None if mode & 0o170000 == 0o040000 => Ok(()),
            Some(_) if mode & 0o170000 == 0o100000 && bytes == size => Ok(()),
            _ => Err(invalid()),
        }
    }
    fn mkdir(&mut self, key: &str, p: &Progress) -> io::Result<()> {
        let mut b = field(self.absent(key, p)?.as_bytes());
        b.extend(0u32.to_be_bytes());
        self.c.request(14, &b, 101)?;
        Ok(())
    }
    fn rename(&mut self, key: &str, to: &str, tag: &str, p: &Progress) -> io::Result<()> {
        let mut b = field(self.verify(key, tag, p)?.as_bytes());
        b.extend(field(self.absent(to, p)?.as_bytes()));
        self.c.request(18, &b, 101)?;
        Ok(())
    }
    fn remove(&mut self, key: &str, tag: &str, p: &Progress) -> io::Result<()> {
        let b = field(self.verify(key, tag, p)?.as_bytes());
        self.c
            .request(if key.ends_with('/') { 15 } else { 13 }, &b, 101)?;
        Ok(())
    }
    fn put(
        &mut self,
        upload: Upload<'_>,
        mut file: File,
        size: u64,
        p: &Progress,
    ) -> io::Result<()> {
        let key = upload.temp;
        let path = self.absent(key, p)?;
        let mut b = field(path.as_bytes());
        // WRITE | CREAT | EXCL, 不允许截断已有文件
        b.extend(42u32.to_be_bytes());
        b.extend(0u32.to_be_bytes());
        let h = self.c.request(3, &b, 102)?.ok_or_else(invalid)?;
        if h.len() > 260 || string(&mut h.as_slice())?.len() + 4 != h.len() {
            return Err(invalid());
        }
        let mut pos = 0;
        let mut buf = vec![0; READ as usize];
        while pos < size {
            let mut ids = Vec::new();
            while pos < size && ids.len() < 8 {
                p.check()?;
                let n = (size - pos).min(READ) as usize;
                file.read_exact(&mut buf[..n])?;
                let mut packet = h.clone();
                packet.extend(pos.to_be_bytes());
                packet.extend(field(&buf[..n]));
                ids.push(self.c.send(6, &packet)?);
                pos += n as u64;
            }
            while !ids.is_empty() {
                p.check()?;
                let (kind, id, data) = self.c.recv()?;
                let i = ids.iter().position(|v| *v == id).ok_or_else(invalid)?;
                ids.swap_remove(i);
                if kind != 101 || u32be(&mut data.as_slice())? != 0 {
                    return Err(invalid());
                }
                p.activity.fetch_add(1, Ordering::Relaxed);
            }
            p.advance(pos);
        }
        if self.c.size(&h)? != size {
            return Err(invalid());
        }
        self.c.request(4, &h, 101)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture<'a>(
        root: &'a Location,
        packets: &[(u8, Vec<u8>)],
    ) -> Ssh<'a, Vec<u8>, std::io::Cursor<Vec<u8>>> {
        let mut wire = vec![];
        for (i, (kind, data)) in packets.iter().enumerate() {
            let mut reply = vec![*kind];
            reply.extend((4 + i as u32).to_be_bytes());
            reply.extend(data);
            wire.extend(field(&reply));
        }
        Ssh {
            root,
            c: Channel {
                serial: 3,
                input: Vec::new(),
                output: std::io::Cursor::new(wire),
            },
        }
    }
    fn status(code: u32) -> (u8, Vec<u8>) {
        (101, code.to_be_bytes().to_vec())
    }
    fn stat(mode: u32) -> (u8, Vec<u8>) {
        let mut b = 5u32.to_be_bytes().to_vec();
        b.extend(3u64.to_be_bytes());
        b.extend(mode.to_be_bytes());
        (105, b)
    }
    fn root() -> Location {
        Location::parse("sftp://localhost/", "", String::new()).unwrap()
    }
    #[test]
    fn chmod_only_sets_permissions_and_checks_both_snapshots() {
        let loc = root();
        let item: object::Object = serde_json::from_value(serde_json::json!({
            "key": "file", "name": "file", "folder": false, "size": 3, "owner": "fixture",
            "etag": "\"123-3\"", "rights": {"mode": 0o640}
        }))
        .unwrap();
        let version = |mode| {
            let (kind, mut data) = stat(mode);
            data[3] |= 8;
            data.extend(120u32.to_be_bytes());
            data.extend(123u32.to_be_bytes());
            (kind, data)
        };
        let patch = object::ModePatch::exact(0o644);
        let p = Progress::default();
        let mut s = fixture(&loc, &[version(0o100640), status(0), version(0o100644)]);
        assert!(s.chmod(&item, patch, &p).unwrap());
        let mut sent = s.c.input.as_slice();
        for (id, op) in [(4u32, 7u8), (5, 9), (6, 7)] {
            let mut data = string(&mut sent).unwrap();
            assert_eq!(take(&mut data, 1).unwrap(), &[op]);
            assert_eq!(u32be(&mut data).unwrap(), id);
            assert_eq!(string(&mut data).unwrap(), b"/file");
            if op == 9 {
                assert_eq!(u32be(&mut data).unwrap(), 4);
                assert_eq!(u32be(&mut data).unwrap(), 0o644);
            }
            assert!(data.is_empty());
        }
        assert!(sent.is_empty());
        for mode in [0o100600, 0o120640] {
            let mut s = fixture(&loc, &[version(mode)]);
            assert!(s.chmod(&item, patch, &p).is_err());
            assert_eq!(s.c.serial, 4);
        }
        let mut s = fixture(&loc, &[version(0o100640), status(0), version(0o100640)]);
        assert!(s.chmod(&item, patch, &p).is_err());
    }
    #[test]
    fn upload_recheck_only_stats_exact_files_and_folders() {
        let loc = root();
        for (reply, expected, ok) in [
            (stat(0o100000), Some(3), true),
            (stat(0o100000), Some(0), false),
            (stat(0o100000), None, false),
            (stat(0o040000), None, true),
            (stat(0o040000), Some(3), false),
            (stat(0o120000), Some(3), false),
            (status(2), Some(3), false),
            (status(3), None, false),
        ] {
            let mut s = fixture(&loc, &[reply]);
            let key = if expected.is_none() {
                "target/"
            } else {
                "target"
            };
            assert_eq!(
                s.check_uploaded(key, expected, &Progress::default())
                    .is_ok(),
                ok
            );
            // SSH_FXP_LSTAT, 一次只读查询, 不允许重放 PUT 或 RENAME
            assert_eq!(s.c.input[4], 7);
            assert_eq!(s.c.serial, 4);
        }
        let mut s = fixture(&loc, &[stat(0o120000)]);
        let p = Progress::default();
        assert!(s.check_uploaded("dir/target", Some(3), &p).is_err());
        assert_eq!(s.c.serial, 4);
        p.cancel();
        assert!(s.check_uploaded("target", Some(3), &p).is_err());
        assert_eq!(s.c.serial, 4);
    }
    #[test]
    fn lists_root_and_rejects_parent_link() {
        let loc = root();
        let p = Progress::default();
        let mut s = fixture(
            &loc,
            &[
                stat(0o040000),
                (102, field(b"h")),
                status(1),
                status(0),
                stat(0o120000),
            ],
        );
        assert!(s.list("", &p).unwrap().is_empty());
        assert!(s.mkdir("link/new/", &p).is_err());
    }
    #[test]
    fn wrong_handle_length_stops_before_publish() {
        use std::io::Seek;
        let loc = root();
        let p = Progress::default();
        let mut attrs = stat(0o100000);
        attrs.1[4..12].copy_from_slice(&0u64.to_be_bytes());
        let mut s = fixture(&loc, &[status(2), (102, field(b"h")), status(0), attrs]);
        let mut f = tempfile::tempfile().unwrap();
        f.write_all(b"abc").unwrap();
        f.rewind().unwrap();
        assert_eq!(
            s.put(
                Upload {
                    temp: "temp",
                    target: "target",
                    replace: None
                },
                f,
                3,
                &p
            )
            .unwrap_err()
            .kind(),
            io::ErrorKind::InvalidData
        );
        let mut sent = s.c.input.as_slice();
        for kind in [7, 3, 6, 8] {
            assert_eq!(string(&mut sent).unwrap()[0], kind);
        }
        assert!(sent.is_empty());
    }

    #[test]
    fn create_write_close_move_and_remove() {
        use std::io::Seek;
        let loc = root();
        let p = Progress::default();
        let mut s = fixture(
            &loc,
            &[
                status(2),
                status(0),
                status(2),
                (102, field(b"h")),
                status(0),
                stat(0o100000),
                status(0),
                stat(0o100000),
                status(2),
                status(0),
                stat(0o100000),
                status(0),
                stat(0o040000),
                status(0),
            ],
        );
        s.mkdir("d/", &p).unwrap();
        let mut f = tempfile::tempfile().unwrap();
        f.write_all(b"abc").unwrap();
        f.rewind().unwrap();
        s.put(
            Upload {
                temp: "temp",
                target: "target",
                replace: None,
            },
            f,
            3,
            &p,
        )
        .unwrap();
        assert_eq!(p.bytes(), 3);
        s.rename("temp", "new", "", &p).unwrap();
        s.remove("new", "", &p).unwrap();
        s.remove("d/", "", &p).unwrap();
        let mut buf = s.c.input.as_slice();
        let mut ops = vec![];
        while !buf.is_empty() {
            let msg = string(&mut buf).unwrap();
            ops.push(msg[0]);
            if msg[0] == 3 {
                let mut data = &msg[5..];
                assert_eq!(string(&mut data).unwrap(), b"/temp");
                assert_eq!(u32be(&mut data).unwrap(), 42)
            }
        }
        assert_eq!(ops, [7, 14, 7, 3, 6, 8, 4, 7, 7, 18, 7, 13, 7, 15]);
    }
    #[test]
    fn conflict_denial_and_cancellation_do_not_issue_writes() {
        let loc = root();
        let p = Progress::default();
        let mut s = fixture(&loc, &[stat(0o100000), status(3)]);
        assert_eq!(
            s.mkdir("taken/", &p).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(
            s.mkdir("secret/", &p).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        p.cancel();
        assert_eq!(
            s.mkdir("cancel/", &p).unwrap_err().kind(),
            io::ErrorKind::Interrupted
        );
        assert_eq!(s.c.serial, 5)
    }
}
