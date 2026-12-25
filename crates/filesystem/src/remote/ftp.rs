//! FTP 和 FTPS, 由系统 curl 管理控制和数据连接, 不执行来自用户输入的 FTP 命令
use super::*;
use object::files::{Session, Upload, resolve};
use xfm_core::FtpSecurity;
mod listing;

mod write;
pub(super) struct Client<'a> {
    root: &'a Location,
    current: Option<object::FtpAccess>,
    staged: Option<(String, String, u64)>,
}
impl<'a> Client<'a> {
    pub(super) fn new(root: &'a Location) -> Self {
        Self {
            root,
            staged: None,
            current: None,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Request {
    Facts,
    Legacy,
    File(u64),
    Upload,
    Control,
}

fn command(loc: &Location, request: Request) -> io::Result<Command> {
    let opts = loc.ftp.ok_or_else(invalid)?;
    let implicit = opts.security == FtpSecurity::ImplicitTls;
    let protocols = if implicit { "=ftps" } else { "=ftp" };
    let mut cmd = if request == Request::Upload {
        let mut cmd = curl::base(protocols)?;
        // stdin 只传已打开的文件流. 登录信息仅供本次子进程展开, 不写磁盘或命令行
        if !loc.auth.user.is_empty() {
            cmd.env(
                "XFM_CURL_LOGIN",
                format!("{}:{}", loc.auth.user, loc.auth.password),
            )
            .args([
                "--variable",
                "%XFM_CURL_LOGIN",
                "--expand-user",
                "{{XFM_CURL_LOGIN}}",
            ]);
        }
        cmd.args(["--upload-file", "-"]);
        cmd
    } else {
        curl::command(protocols)?
    };
    // 用服务端登录目录作为起点. 显式 TLS 在普通 FTP 端口要求升级, 绝不回退到明文
    let url = loc.url.as_str().replace(';', "%3B");
    let url = if opts.security == FtpSecurity::ExplicitTls {
        url.replacen("ftps://", "ftp://", 1)
    } else {
        url
    };
    if opts.security != FtpSecurity::Plain {
        cmd.arg("--ssl-reqd");
    }
    // 绕开系统代理环境变量, 避免 FTP 被转换成代理的 HTTP 请求
    cmd.args(["--noproxy", "*", "--ftp-method", "multicwd"]);
    if opts.active {
        cmd.args(["--ftp-port", "-"]);
    } else {
        // PASV 不能把数据请求重定向到第三方地址
        cmd.args(["--ftp-pasv", "--ftp-skip-pasv-ip"]);
    }
    if request == Request::Facts {
        cmd.args(["--request", "MLSD"]);
    }
    if request == Request::Control {
        cmd.arg("--head");
    }
    cmd.arg("--url").arg(url);
    Ok(cmd)
}

fn request(
    loc: &Location,
    op: Request,
    out: &mut (dyn Write + Send),
    p: &Progress,
) -> io::Result<()> {
    let mut cmd = command(loc, op)?;
    let (max, count) = match op {
        Request::File(n) => (n, true),
        _ => (LIMIT, false),
    };
    p.run(&mut cmd, Completion::Curl, move |mut input, mut output| {
        input.write_all(curl::config(&loc.auth).as_bytes())?;
        drop(input);
        match &curl::stream(&mut output, out, count, max, p)? {
            b"226" | b"250" => Ok(()),
            b"500" | b"501" | b"502" | b"504" if matches!(op, Request::Facts | Request::Legacy) => {
                Err(io::ErrorKind::Unsupported.into())
            }
            b"530" | b"532" | b"550" => Err(io::ErrorKind::PermissionDenied.into()),
            b"421" | b"425" | b"426" => Err(io::ErrorKind::ConnectionAborted.into()),
            _ => Err(io::ErrorKind::ConnectionRefused.into()),
        }
    })
}

pub(super) fn list(loc: &Location, p: &Progress) -> io::Result<Vec<Entry>> {
    let (data, facts) = read_listing(loc, p)?;
    listing::parse(std::str::from_utf8(&data).map_err(|_| invalid())?, facts, p)
}

fn read_listing(loc: &Location, p: &Progress) -> io::Result<(Vec<u8>, bool)> {
    let mut data = Vec::new();
    let facts = match request(loc, Request::Facts, &mut data, p) {
        Ok(()) => true,
        Err(e) if e.kind() == io::ErrorKind::Unsupported => {
            data.clear();
            request(loc, Request::Legacy, &mut data, p)?;
            false
        }
        Err(e) => return Err(e),
    };
    Ok((data, facts))
}

pub(super) fn fetch(
    parent: &Location,
    name: &str,
    version: &str,
    size: u64,
    out: &mut (dyn Write + Send),
    p: &Progress,
) -> io::Result<()> {
    // FTP 没有条件读取, 取回前后检查目录元数据, 长度或版本不符时不发布临时文件
    let inspect = || {
        list(parent, p)?
            .into_iter()
            .find(|e| {
                e.name == name
                    && !e.folder
                    && e.bytes == Some(size)
                    && e.version.as_deref() == Some(version)
            })
            .ok_or_else(invalid)
    };
    let loc = parent.child(&inspect()?)?;
    request(&loc, Request::File(size), out, p)?;
    if p.bytes() != size {
        return Err(invalid());
    }
    inspect()?;
    p.check()
}

pub(super) fn legacy_modes(dir: &Location, p: &Progress) -> io::Result<Vec<Entry>> {
    let mut data = Vec::new();
    request(dir, Request::Legacy, &mut data, p)?;
    listing::parse_entries(
        std::str::from_utf8(&data).map_err(|_| invalid())?,
        false,
        p,
        true,
    )
}
impl Session for Client<'_> {
    fn directory_access(&self) -> Option<object::FtpAccess> {
        self.current
    }
    fn mode_children(&mut self, folder: &object::Object, p: &Progress) -> io::Result<Vec<Entry>> {
        write::check_folder(self.root, folder, p)?;
        self.list(folder.identity().0, p)
    }
    fn chmod(
        &mut self,
        o: &object::Object,
        patch: object::ModePatch,
        p: &Progress,
    ) -> io::Result<bool> {
        write::chmod(self.root, o, patch, p)
    }
    fn list(&mut self, key: &str, p: &Progress) -> io::Result<Vec<Entry>> {
        let loc = resolve(self.root, key)?;
        self.current = None;
        let (data, facts) = read_listing(&loc, p)?;
        listing::directory(
            std::str::from_utf8(&data).map_err(|_| invalid())?,
            facts,
            p,
            self.root.ftp.is_some_and(|v| v.writable),
            &mut self.current,
        )
    }
    fn get(
        &mut self,
        key: &str,
        version: &str,
        size: u64,
        out: &mut (dyn Write + Send),
        p: &Progress,
    ) -> io::Result<()> {
        let (parent, name) = key.split_at(key.rfind('/').map_or(0, |n| n + 1));
        if !component(name) {
            return Err(invalid());
        }
        fetch(&resolve(self.root, parent)?, name, version, size, out, p)
    }
    fn put(&mut self, upload: Upload<'_>, file: File, size: u64, p: &Progress) -> io::Result<()> {
        self.staged = None;
        let tag = write::upload(self.root, upload, file, size, p)?;
        self.staged = Some((upload.temp.into(), tag, size));
        Ok(())
    }
    fn publish(
        &mut self,
        from: &str,
        to: &str,
        replace: Option<&str>,
        p: &Progress,
    ) -> io::Result<()> {
        let (key, tag, size) = self
            .staged
            .take()
            .filter(|v| v.0 == from)
            .ok_or_else(invalid)?;
        write::rename(self.root, &key, to, &tag, Some(size), replace, p)
    }
    fn mkdir(&mut self, key: &str, p: &Progress) -> io::Result<()> {
        write::mkdir(self.root, key, p)
    }
    fn rename(&mut self, key: &str, to: &str, version: &str, p: &Progress) -> io::Result<()> {
        write::rename(self.root, key, to, version, None, None, p)
    }
    fn remove(&mut self, key: &str, version: &str, p: &Progress) -> io::Result<()> {
        write::remove(self.root, key, version, p)
    }
}

#[cfg(test)]
mod tests;
