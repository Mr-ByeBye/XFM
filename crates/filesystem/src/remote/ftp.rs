//! 只读 FTP, 由系统 curl 管理控制和数据连接, 不执行来自用户输入的 FTP 命令
use super::*;
use object::files::{Session, resolve};
use xfm_core::FtpSecurity;
mod listing;

pub(super) struct Reader<'a>(pub(super) &'a Location);

#[derive(Clone, Copy, PartialEq)]
enum Request {
    Facts,
    Legacy,
    File(u64),
}

fn command(loc: &Location, request: Request) -> io::Result<Command> {
    let opts = loc.ftp.ok_or_else(invalid)?;
    let implicit = opts.security == FtpSecurity::ImplicitTls;
    let mut cmd = curl::command(if implicit { "=ftps" } else { "=ftp" })?;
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
            b"500" | b"501" | b"502" | b"504" if op == Request::Facts => {
                Err(io::ErrorKind::Unsupported.into())
            }
            b"530" | b"532" | b"550" => Err(io::ErrorKind::PermissionDenied.into()),
            b"421" | b"425" | b"426" => Err(io::ErrorKind::ConnectionAborted.into()),
            _ => Err(io::ErrorKind::ConnectionRefused.into()),
        }
    })
}

pub(super) fn list(loc: &Location, p: &Progress) -> io::Result<Vec<Entry>> {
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
    listing::parse(std::str::from_utf8(&data).map_err(|_| invalid())?, facts, p)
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

impl Session for Reader<'_> {
    fn list(&mut self, key: &str, p: &Progress) -> io::Result<Vec<Entry>> {
        list(&resolve(self.0, key)?, p)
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
        fetch(&resolve(self.0, parent)?, name, version, size, out, p)
    }
    fn put(&mut self, _: &str, _: File, _: u64, _: &Progress) -> io::Result<()> {
        Err(io::ErrorKind::PermissionDenied.into())
    }
    fn mkdir(&mut self, _: &str, _: &Progress) -> io::Result<()> {
        Err(io::ErrorKind::PermissionDenied.into())
    }
    fn rename(&mut self, _: &str, _: &str, _: &str, _: &Progress) -> io::Result<()> {
        Err(io::ErrorKind::PermissionDenied.into())
    }
    fn remove(&mut self, _: &str, _: &str, _: &Progress) -> io::Result<()> {
        Err(io::ErrorKind::PermissionDenied.into())
    }
}

#[cfg(test)]
mod tests;
