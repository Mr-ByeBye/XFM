//! 只用系统 OpenSSH 的 SFTP 子系统. 使用 v3 长度前缀包而非解析 ls 文本或拼接远端命令
use super::*;
const READ: u64 = 32768;
fn take<'a>(b: &mut &'a [u8], n: usize) -> io::Result<&'a [u8]> {
    let (v, rest) = b.split_at_checked(n).ok_or_else(invalid)?;
    *b = rest;
    Ok(v)
}
fn u32be(b: &mut &[u8]) -> io::Result<u32> {
    Ok(u32::from_be_bytes(
        take(b, 4)?.try_into().map_err(|_| invalid())?,
    ))
}
fn string<'a>(b: &mut &'a [u8]) -> io::Result<&'a [u8]> {
    let n = u32be(b)? as usize;
    take(b, n)
}
fn field(data: &[u8]) -> Vec<u8> {
    let mut v = (data.len() as u32).to_be_bytes().to_vec();
    v.extend(data);
    v
}
fn attrs(b: &mut &[u8]) -> io::Result<(Option<u64>, u32, Option<u32>)> {
    let flags = u32be(b)?;
    if flags & !0x8000000f != 0 {
        return Err(invalid());
    }
    let bytes = if flags & 1 != 0 {
        Some(u64::from_be_bytes(
            take(b, 8)?.try_into().map_err(|_| invalid())?,
        ))
    } else {
        None
    };
    if flags & 2 != 0 {
        take(b, 8)?;
    }
    let mode = if flags & 4 != 0 { u32be(b)? } else { 0 };
    let modified = if flags & 8 != 0 {
        u32be(b)?;
        Some(u32be(b)?)
    } else {
        None
    };
    if flags & 0x80000000 != 0 {
        let n = u32be(b)?;
        if n > 1024 {
            return Err(invalid());
        }
        for _ in 0..n {
            string(b)?;
            string(b)?;
        }
    }
    Ok((bytes, mode & 0o170000, modified))
}
fn names(mut b: &[u8], rows: &mut Vec<Entry>) -> io::Result<()> {
    let count = u32be(&mut b)? as usize;
    if count == 0 || rows.len() + count > MAX_ITEMS {
        return Err(invalid());
    }
    for _ in 0..count {
        let name = string(&mut b)?;
        string(&mut b)?;
        let (bytes, mode, mtime) = attrs(&mut b)?;
        let Ok(name) = std::str::from_utf8(name) else {
            continue;
        };
        if component(name) && matches!(mode, 0o040000 | 0o100000) {
            rows.push(Entry {
                name: name.into(),
                version: mtime.map(|v| format!("\"{v}-{}\"", bytes.unwrap_or(0))),
                folder: mode == 0o040000,
                bytes,
            });
        }
    }
    if !b.is_empty() {
        return Err(invalid());
    }
    Ok(())
}
struct Channel<W, R> {
    input: W,
    output: R,
    serial: u32,
}
impl<W: Write, R: Read> Channel<W, R> {
    fn send(&mut self, op: u8, body: &[u8]) -> io::Result<u32> {
        self.serial = self.serial.checked_add(1).ok_or_else(invalid)?;
        let mut packet = Vec::with_capacity(body.len() + 9);
        packet.extend((body.len() as u32 + 5).to_be_bytes());
        packet.push(op);
        packet.extend(self.serial.to_be_bytes());
        packet.extend(body);
        self.input.write_all(&packet)?;
        self.input.flush()?;
        Ok(self.serial)
    }
    fn recv(&mut self) -> io::Result<(u8, u32, Vec<u8>)> {
        let mut head = [0u8; 9];
        self.output.read_exact(&mut head)?;
        let len = u32be(&mut &head[..4])? as usize;
        if !(5..=1024 * 1024).contains(&len) {
            return Err(invalid());
        }
        let mut data = vec![0; len - 5];
        self.output.read_exact(&mut data)?;
        Ok((head[4], u32be(&mut &head[5..])?, data))
    }
    fn request(&mut self, op: u8, body: &[u8], want: u8) -> io::Result<Option<Vec<u8>>> {
        let n = self.send(op, body)?;
        let (kind, id, data) = self.recv()?;
        if id != n {
            return Err(invalid());
        }
        if kind == 101 {
            match u32be(&mut data.as_slice())? {
                0 if want == 101 => return Ok(None),
                1 if op == 12 => return Ok(None),
                2 => return Err(io::ErrorKind::NotFound.into()),
                3 => return Err(io::ErrorKind::PermissionDenied.into()),
                _ => return Err(invalid()),
            }
        }
        if kind != want {
            return Err(invalid());
        }
        Ok(Some(data))
    }
    fn open(&mut self, path: &[u8], folder: bool) -> io::Result<Vec<u8>> {
        // INIT 包使用版本号 3 代替普通请求编号
        if self.serial == 0 {
            self.serial = 2;
            self.request(1, &[], 2)?;
        }
        let mut body = field(path);
        if !folder {
            body.extend(1u32.to_be_bytes());
            body.extend(0u32.to_be_bytes());
        }
        let handle = self
            .request(if folder { 11 } else { 3 }, &body, 102)?
            .ok_or_else(invalid)?;
        if handle.len() > 260 || string(&mut handle.as_slice())?.len() + 4 != handle.len() {
            return Err(invalid());
        }
        Ok(handle)
    }
    fn size(&mut self, h: &[u8]) -> io::Result<u64> {
        let data = self.request(8, h, 105)?.ok_or_else(invalid)?;
        let (size, mode, _) = attrs(&mut data.as_slice())?;
        if mode != 0o100000 {
            return Err(invalid());
        }
        size.ok_or_else(invalid)
    }
    fn files(&mut self, path: &[u8], p: &Progress) -> io::Result<Vec<Entry>> {
        let h = self.open(path, true)?;
        let mut rows = Vec::new();
        let mut total = 0;
        while let Some(data) = self.request(12, &h, 104)? {
            p.check()?;
            total += data.len() as u64;
            if total > LIMIT {
                return Err(invalid());
            }
            names(&data, &mut rows)?;
            p.activity.fetch_add(1, Ordering::Relaxed);
            p.advance(total);
        }
        self.request(4, &h, 101)?;
        Ok(rows)
    }
    fn download(
        &mut self,
        path: &[u8],
        out: &mut impl Write,
        expected: Option<u64>,
        p: &Progress,
    ) -> io::Result<()> {
        let h = self.open(path, false)?;
        let size = self.size(&h)?;
        if expected.is_some_and(|n| n != size) {
            return Err(invalid());
        }
        let mut pos = 0;
        // 每轮最多八个在途读取, 接受乱序回复, 写盘始终按偏移顺序
        while pos < size {
            let mut queue = Vec::new();
            let mut next = pos;
            while next < size && queue.len() < 8 {
                let len = (size - next).min(READ);
                let mut data = h.clone();
                data.extend(next.to_be_bytes());
                data.extend((len as u32).to_be_bytes());
                queue.push((self.send(5, &data)?, len, None));
                next += len;
            }
            let mut received = pos;
            for _ in 0..queue.len() {
                p.check()?;
                let (kind, id, bytes) = self.recv()?;
                let Some((_, n, chunk)) = queue.iter_mut().find(|(i, _, _)| *i == id) else {
                    return Err(invalid());
                };
                if kind != 103
                    || chunk.is_some()
                    || string(&mut bytes.as_slice())?.len() != *n as usize
                {
                    return Err(invalid());
                }
                *chunk = Some(bytes);
                // 以已核实的响应字节更新活跃时间, 慢连接无需等整批按序落盘.
                received += *n;
                p.activity.fetch_add(1, Ordering::Relaxed);
                p.advance(received);
            }
            for (_, n, chunk) in queue {
                let data = chunk.ok_or_else(invalid)?;
                out.write_all(string(&mut data.as_slice())?)?;
                pos += n;
                p.check()?;
            }
        }
        if self.size(&h)? != size {
            return Err(invalid());
        }
        self.request(4, &h, 101)?;
        Ok(())
    }
}

fn command(loc: &Location) -> io::Result<Command> {
    #[cfg(target_os = "macos")]
    let mut cmd = Command::new("/usr/bin/ssh");
    #[cfg(windows)]
    let mut cmd = Command::new(system()?.join(r"OpenSSH\ssh.exe"));
    let host = loc
        .url
        .host_str()
        .ok_or_else(invalid)?
        .trim_matches(['[', ']']);
    if host.is_empty()
        || !host
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-.:_".contains(&c))
    {
        return Err(invalid());
    }
    cmd.args([
        "-F",
        "none",
        "-T",
        "-oBatchMode=yes",
        "-oStrictHostKeyChecking=yes",
        "-oUpdateHostKeys=no",
        "-oForwardAgent=no",
        "-oConnectTimeout=10",
        "-oClearAllForwardings=yes",
        "-oPasswordAuthentication=no",
        "-p",
        &loc.url.port().unwrap_or(22).to_string(),
    ]);
    if !loc.auth.user.is_empty() {
        cmd.arg("-l").arg(&loc.auth.user);
    }
    cmd.args(["-s", host, "sftp"]);
    Ok(cmd)
}
pub(super) fn list(loc: &Location, p: &Progress) -> io::Result<Vec<Entry>> {
    let path = text(loc.url.path())?;
    p.run(
        &mut command(loc)?,
        Completion::SftpClose,
        |input, output| {
            Channel {
                input,
                output,
                serial: 0,
            }
            .files(path.as_bytes(), p)
        },
    )
}
pub(super) fn get(
    loc: &Location,
    out: &mut File,
    expect: Option<u64>,
    p: &Progress,
) -> io::Result<()> {
    let path = text(loc.url.path())?;
    p.run(
        &mut command(loc)?,
        Completion::SftpClose,
        |input, output| {
            Channel {
                input,
                output,
                serial: 0,
            }
            .download(path.as_bytes(), out, expect, p)
        },
    )
}
mod write;
pub(super) use write::session;
#[cfg(test)]
mod tests {
    use super::*;
    fn packet(kind: u8, id: u32, body: &[u8]) -> Vec<u8> {
        let mut b = vec![kind];
        b.extend(id.to_be_bytes());
        b.extend(body);
        field(&b)
    }
    fn meta(mode: u32, size: u64) -> Vec<u8> {
        let mut data = 5u32.to_be_bytes().to_vec();
        data.extend(size.to_be_bytes());
        data.extend(mode.to_be_bytes());
        data
    }
    fn start() -> Vec<u8> {
        [packet(2, 3, &[]), packet(102, 4, &field(b"h"))].concat()
    }
    #[test]
    fn parses_utf8_files_and_skips_links_and_traversals() {
        let mut list = 4u32.to_be_bytes().to_vec();
        for (name, mode) in [
            ("a b", 0o040000),
            ("合约.txt", 0o100000),
            ("..", 0o040000),
            ("link", 0o120000),
        ] {
            list.extend(field(name.as_bytes()));
            list.extend(field(b""));
            list.extend(meta(mode, 3));
        }
        let stream = [
            start(),
            packet(104, 5, &list),
            packet(101, 6, &1u32.to_be_bytes()),
            packet(101, 7, &[0; 4]),
        ]
        .concat();
        let rows = Channel {
            input: vec![],
            output: stream.as_slice(),
            serial: 0,
        }
        .files(b"/", &Default::default())
        .unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows[0].folder);
        assert_eq!(rows[1].name, "合约.txt");
        assert!(names(&list[0..12], &mut vec![]).is_err());
    }
    #[test]
    fn checks_handles_sizes_short_replies_and_order() {
        for short in [true, false] {
            let attrs = meta(0o100000, READ + 1);
            let a = vec![42; READ as usize - usize::from(short)];
            let stream = [
                start(),
                packet(105, 5, &attrs),
                packet(103, 7, &field(b"!")),
                packet(103, 6, &field(&a)),
                packet(105, 8, &attrs),
                packet(101, 9, &[0; 4]),
            ]
            .concat();
            let mut data = vec![];
            let progress = Progress::default();
            let res = Channel {
                input: vec![],
                output: stream.as_slice(),
                serial: 0,
            }
            .download(b"/foo", &mut data, None, &progress);
            // 最后一块先返回就应推进看门狗, 即便随后第一块校验失败.
            assert_eq!(progress.bytes(), if short { 1 } else { READ + 1 });
            assert_eq!(res.is_err(), short);
            if !short {
                assert_eq!(data, [a, b"!".to_vec()].concat());
            }
        }
    }
}
