//! WebDAV 和 FTP 共用系统 curl, 通过管道传入凭据并从正文分离响应码
use super::*;

pub(super) fn command(protocols: &str) -> io::Result<Command> {
    let mut cmd = base(protocols)?;
    cmd.args(["--config", "-"]);
    Ok(cmd)
}

pub(super) fn base(protocols: &str) -> io::Result<Command> {
    #[cfg(target_os = "macos")]
    let mut cmd = Command::new("/usr/bin/curl");
    #[cfg(windows)]
    let mut cmd = Command::new(system()?.join("curl.exe"));
    // 禁用用户启动配置, URL 通配和重定向. 登录信息不能出现在进程参数或 URL
    cmd.env_remove("SSLKEYLOGFILE").args([
        "-q",
        "--globoff",
        "--proto",
        protocols,
        "--silent",
        "--fail",
        "--connect-timeout",
        "10",
        "--no-location",
        "--write-out",
        "%{response_code}",
    ]);
    Ok(cmd)
}

pub(super) fn config(login: &Login) -> zeroize::Zeroizing<String> {
    let mut config = zeroize::Zeroizing::new(String::new());
    if !login.user.is_empty() {
        config.push_str("user = \"");
        for ch in login
            .user
            .chars()
            .chain([':'])
            .chain(login.password.chars())
        {
            if matches!(ch, '\\' | '"') {
                config.push('\\');
            }
            config.push(ch);
        }
        config.push_str("\"\n");
    }
    config
}

// 状态码占最后三个字节, 保留跨读取块的尾部. 目录核对不能影响下载进度
pub(super) fn stream(
    input: &mut impl Read,
    out: &mut (impl Write + ?Sized),
    count_bytes: bool,
    max: u64,
    p: &Progress,
) -> io::Result<[u8; 3]> {
    let mut buf = vec![0; BLOCK + 3];
    let mut carry = 0;
    let mut total = 0u64;
    loop {
        p.check()?;
        let n = input.read(&mut buf[carry..])?;
        if n == 0 {
            break;
        }
        let size = n + carry;
        let take = size.saturating_sub(3);
        total += take as u64;
        if total > max {
            return Err(invalid());
        }
        out.write_all(&buf[..take])?;
        if count_bytes {
            p.advance(total)
        } else {
            p.activity.fetch_add(1, Ordering::Relaxed);
        }
        buf.copy_within(take..size, 0);
        carry = size - take;
    }
    buf[..carry].try_into().map_err(|_| invalid())
}
