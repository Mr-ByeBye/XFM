//! 只把公开主机密钥写入临时 known_hosts, 认证信息仅由一次性的 askpass 子进程读取
use super::*;
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD},
};
use sha2::{Digest, Sha256};
use xfm_core::{SshIdentity, SshOptions};
mod askpass;
pub use askpass::run_askpass;

#[derive(Debug)]
struct HostChanged;
impl std::fmt::Display for HostChanged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SFTP host key mismatch")
    }
}
impl std::error::Error for HostChanged {}
pub fn host_changed(e: &io::Error) -> bool {
    e.get_ref().is_some_and(|v| v.is::<HostChanged>())
}
pub(in crate::remote) fn changed() -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, HostChanged)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrivateKeyError {
    Permissions,
    Passphrase,
}
impl std::fmt::Display for PrivateKeyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Permissions => "SSH private key permissions too open",
            Self::Passphrase => "SSH private key passphrase rejected",
        })
    }
}
impl std::error::Error for PrivateKeyError {}

pub(in crate::remote) fn diagnostic(msg: &str) -> Option<io::Error> {
    use io::ErrorKind::PermissionDenied;
    // OpenSSH 会在具体原因后追加通用拒绝消息. 主机身份告警始终优先
    if msg.contains("Host key verification failed")
        || msg.contains("REMOTE HOST IDENTIFICATION HAS CHANGED")
    {
        return Some(changed());
    }
    if msg.lines().any(|line| {
        line.contains("UNPROTECTED PRIVATE KEY FILE!")
            || (line.starts_with("Permissions ") && line.ends_with(" are too open."))
            || (line.starts_with("Load key ") && line.ends_with(": bad permissions"))
    }) {
        return Some(io::Error::new(
            PermissionDenied,
            PrivateKeyError::Permissions,
        ));
    }
    if msg
        .lines()
        .any(|line| line.starts_with("Load key ") && line.contains(": incorrect passphrase"))
    {
        return Some(io::Error::new(
            PermissionDenied,
            PrivateKeyError::Passphrase,
        ));
    }
    (msg.contains("Permission denied")
        || msg.contains("bad permissions")
        || msg.contains("incorrect passphrase"))
    .then(|| PermissionDenied.into())
}

#[test]
fn ssh_diagnostics_keep_specific_reasons_without_paths() {
    for line in [
        "@ WARNING: UNPROTECTED PRIVATE KEY FILE! @",
        "Permissions 0644 for 'fixture' are too open.",
        "Load key \"fixture\": bad permissions",
    ] {
        let error = diagnostic(&format!("{line}\r\nPermission denied (publickey).")).unwrap();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(
            error.get_ref().unwrap().downcast_ref::<PrivateKeyError>(),
            Some(&PrivateKeyError::Permissions)
        );
        assert!(!error.to_string().contains("fixture"));
        assert!(host_changed(
            &diagnostic(&format!("{line}\nHost key verification failed.")).unwrap()
        ));
    }
    let error =
        diagnostic("Load key \"fixture\": incorrect passphrase supplied to decrypt private key")
            .unwrap();
    assert_eq!(
        error.get_ref().unwrap().downcast_ref::<PrivateKeyError>(),
        Some(&PrivateKeyError::Passphrase)
    );
    assert!(
        diagnostic("Permission denied (publickey).")
            .unwrap()
            .get_ref()
            .is_none()
    );
    assert!(diagnostic("Connection reset").is_none());
}

fn tool(name: &str) -> io::Result<Command> {
    #[cfg(windows)]
    let mut cmd = Command::new(system()?.join("OpenSSH").join(format!("{name}.exe")));
    #[cfg(windows)]
    cmd.creation_flags(0x08000000);
    #[cfg(target_os = "macos")]
    let cmd = Command::new(Path::new("/usr/bin").join(name));
    Ok(cmd)
}
fn host(loc: &Location) -> io::Result<&str> {
    let host = loc
        .url
        .host_str()
        .ok_or_else(invalid)?
        .trim_matches(['[', ']']);
    if !loc.secure_shell()
        || host.is_empty()
        || host.starts_with('-')
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-.:_".contains(&b))
        || loc.url.port() == Some(0)
    {
        return Err(invalid());
    }
    Ok(host)
}
fn fingerprint(key: &str) -> io::Result<String> {
    let (kind, data) = key.split_once(' ').ok_or_else(invalid)?;
    if !matches!(
        kind,
        "ssh-ed25519"
            | "ecdsa-sha2-nistp256"
            | "ecdsa-sha2-nistp384"
            | "ecdsa-sha2-nistp521"
            | "ssh-rsa"
    ) || data.len() > 16384
    {
        return Err(invalid());
    }
    let blob = STANDARD.decode(data).map_err(|_| invalid())?;
    let mut b = blob.as_slice();
    if string(&mut b)? != kind.as_bytes() || b.is_empty() {
        return Err(invalid());
    }
    Ok(format!(
        "{kind} SHA256:{}",
        STANDARD_NO_PAD.encode(Sha256::digest(&blob))
    ))
}

pub struct SshHost {
    pub address: String,
    pub key: String,
    pub fingerprint: String,
}

// 部分 Windows OpenSSH 的 keyscan 无法协商服务器首选的 KEX, 但 ssh 可以.
// 仅向隔离的临时文件收集候选公钥, 不提供凭据, 不请求远程命令或会话.
#[cfg(windows)]
fn probe_with_client(name: &str, port: u16, algorithms: &str) -> io::Result<String> {
    let file = NamedTempFile::new()?.into_temp_path();
    let path = file.to_str().ok_or_else(invalid)?.replace('\\', "/");
    if path.contains(['%', '"', '\n', '\r', '$']) {
        return Err(invalid());
    }
    let mut child = tool("ssh")?
        .args([
            "-F",
            "none",
            "-NT",
            "-oBatchMode=yes",
            "-oPreferredAuthentications=none",
            "-oIdentityAgent=none",
            "-oForwardAgent=no",
            "-oClearAllForwardings=yes",
            "-oConnectTimeout=5",
            "-oHostKeyAlias=xfm-probe",
            "-oStrictHostKeyChecking=accept-new",
            "-oGlobalKnownHostsFile=none",
            "-oUpdateHostKeys=no",
            "-oHashKnownHosts=no",
        ])
        .arg(format!("-oUserKnownHostsFile=\"{path}\""))
        .arg(format!("-oHostKeyAlgorithms={algorithms}"))
        .args(["-l", "xfm-probe", "-p", &port.to_string(), name])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let start = Instant::now();
    loop {
        if child.try_wait()?.is_some() {
            break;
        }
        if start.elapsed() >= Duration::from_secs(6)
            || std::fs::metadata(&file).is_ok_and(|m| m.len() > 0)
        {
            let _ = child.kill();
            child.wait()?;
            break;
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    let text = std::fs::read_to_string(&file)?;
    let key = text
        .trim_end()
        .strip_prefix("xfm-probe ")
        .ok_or(io::ErrorKind::NotConnected)?;
    fingerprint(key)?;
    Ok(key.to_owned())
}
impl Location {
    pub fn same_ssh_host(&self, endpoint: &str) -> bool {
        Url::parse(endpoint).is_ok_and(|u| {
            u.scheme() == "sftp"
                && self.secure_shell()
                && u.host_str() == self.url.host_str()
                && u.port().unwrap_or(22) == self.url.port().unwrap_or(22)
        })
    }
    pub fn with_ssh(mut self, ssh: SshOptions, password: String) -> io::Result<Self> {
        host(&self)?;
        fingerprint(&ssh.host_key)?;
        if password.len() + self.auth.user.len() > 1024 || password.chars().any(char::is_control) {
            return Err(invalid());
        }
        match &ssh.identity {
            SshIdentity::System if !password.is_empty() => return Err(invalid()),
            SshIdentity::Password if password.is_empty() || self.auth.user.is_empty() => {
                return Err(invalid());
            }
            SshIdentity::PrivateKey(p)
                if !Path::new(p).is_absolute()
                    || p.chars().any(char::is_control)
                    || p.contains('%')
                    || self.auth.user.is_empty() =>
            {
                return Err(invalid());
            }
            _ => {}
        }
        self.auth = Arc::new(Login {
            ssh: Some(ssh),
            user: self.auth.user.clone(),
            password,
        });
        Ok(self)
    }
    // 扫描结果只用于展示候选指纹. 用户确认后所有操作仍由 ssh 严格验证同一把公钥
    pub fn probe_ssh_host(&self) -> io::Result<SshHost> {
        let _permit = Permit::acquire(false)?;
        let name = host(self)?;
        let port = self.url.port().unwrap_or(22);
        let address = if port == 22 {
            name.to_string()
        } else {
            format!("[{name}]:{port}")
        };
        let output = tool("ssh-keyscan")?
            .args([
                "-T",
                "5",
                "-t",
                "ed25519,ecdsa,rsa",
                "-p",
                &port.to_string(),
                name,
            ])
            .output()?;
        let mut keys = String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter_map(|line| {
                let mut fields = line.split_ascii_whitespace();
                fields.next()?;
                let key = format!("{} {}", fields.next()?, fields.next()?);
                fingerprint(&key).ok().map(|fp| (key, fp))
            })
            .collect::<Vec<_>>();
        keys.sort_by_key(|(key, _)| {
            if key.starts_with("ssh-ed25519 ") {
                0
            } else if key.starts_with("ecdsa-") {
                1
            } else {
                2
            }
        });
        #[cfg(windows)]
        let fallback = keys.is_empty()
            && String::from_utf8_lossy(&output.stderr).contains("unsupported KEX method");
        #[cfg(windows)]
        if fallback {
            let key = probe_with_client(
                name,
                port,
                "ssh-ed25519,ecdsa-sha2-nistp256,ecdsa-sha2-nistp384,ecdsa-sha2-nistp521,rsa-sha2-512,rsa-sha2-256",
            )?;
            let fp = fingerprint(&key)?;
            keys.push((key, fp));
        }
        if keys.is_empty() {
            return Err(io::ErrorKind::NotConnected.into());
        }
        let mut selected = 0;
        // 已有 OpenSSH 记录优先, 不允许用首次确认覆盖已变更或撤销的密钥
        let mut known = Vec::new();
        if let Some(home) = std::env::home_dir() {
            known.push(home.join(".ssh/known_hosts"));
            known.push(home.join(".ssh/known_hosts2"));
        }
        #[cfg(windows)]
        if let Some(base) = std::env::var_os("ProgramData") {
            known.push(Path::new(&base).join("ssh/ssh_known_hosts"));
        }
        #[cfg(target_os = "macos")]
        known.push("/etc/ssh/ssh_known_hosts".into());
        for file in known {
            if !file.try_exists()? {
                continue;
            }
            let found = tool("ssh-keygen")?
                .args(["-F", &address, "-f"])
                .arg(file)
                .output()?;
            if !found.status.success()
                && (found.status.code() != Some(1) || !found.stderr.is_empty())
            {
                return Err(invalid());
            }
            for line in String::from_utf8_lossy(&found.stdout)
                .lines()
                .filter(|s| !s.starts_with('#'))
            {
                let mut parts = line.split_ascii_whitespace();
                if parts.next().is_some_and(|s| s.starts_with('@')) {
                    return Err(changed());
                }
                let kind = parts.next().ok_or_else(invalid)?;
                let key = format!("{kind} {}", parts.next().ok_or_else(invalid)?);
                // known_hosts 可能记录了同一服务器的多种公钥, 逐种核对
                #[cfg(windows)]
                if fallback
                    && !keys
                        .iter()
                        .any(|(k, _)| k.split_once(' ').is_some_and(|(t, _)| t == kind))
                {
                    let algorithms = match kind {
                        "ssh-rsa" => "rsa-sha2-512,rsa-sha2-256",
                        "ssh-ed25519"
                        | "ecdsa-sha2-nistp256"
                        | "ecdsa-sha2-nistp384"
                        | "ecdsa-sha2-nistp521" => kind,
                        _ => return Err(changed()),
                    };
                    let candidate =
                        probe_with_client(name, port, algorithms).map_err(|_| changed())?;
                    let fp = fingerprint(&candidate)?;
                    keys.push((candidate, fp));
                }
                if let Some(i) = keys.iter().position(|v| v.0 == key) {
                    selected = i
                } else {
                    return Err(changed());
                }
            }
        }
        let (key, fingerprint) = keys.swap_remove(selected);
        Ok(SshHost {
            address,
            key,
            fingerprint,
        })
    }
}

pub(super) struct SessionCommand {
    pub cmd: Command,
    _pin: Option<tempfile::TempPath>,
    _ask: Option<askpass::Relay>,
}
pub(super) fn command(loc: &Location) -> io::Result<SessionCommand> {
    let mut cmd = tool("ssh")?;
    let name = host(loc)?;
    cmd.args([
        "-F",
        "none",
        "-T",
        "-oStrictHostKeyChecking=yes",
        "-oUpdateHostKeys=no",
        "-oForwardAgent=no",
        "-oConnectTimeout=10",
        "-oClearAllForwardings=yes",
        "-oKbdInteractiveAuthentication=no",
        "-oNumberOfPasswordPrompts=1",
        "-p",
        &loc.url.port().unwrap_or(22).to_string(),
    ]);
    let mut pin = None;
    let mut ask = None;
    if let Some(options) = &loc.auth.ssh {
        fingerprint(&options.host_key)?;
        let mut file = NamedTempFile::new()?;
        writeln!(file, "xfm-pinned {}", options.host_key)?;
        file.flush()?;
        let path = file.path().to_str().ok_or_else(invalid)?.replace('\\', "/");
        if path.contains(['%', '"', '\n', '\r', '$']) {
            return Err(invalid());
        }
        cmd.args(["-oHostKeyAlias=xfm-pinned", "-oGlobalKnownHostsFile=none"])
            .arg(format!("-oUserKnownHostsFile=\"{path}\""));
        pin = Some(file.into_temp_path());
    }
    match loc
        .auth
        .ssh
        .as_ref()
        .map(|o| &o.identity)
        .unwrap_or(&SshIdentity::System)
    {
        SshIdentity::Password => {
            cmd.args([
                "-oPreferredAuthentications=password",
                "-oPubkeyAuthentication=no",
                "-oPasswordAuthentication=yes",
            ]);
        }
        SshIdentity::PrivateKey(path) => {
            if !Path::new(path).is_file() {
                return Err(io::ErrorKind::NotFound.into());
            }
            cmd.args([
                "-oPreferredAuthentications=publickey",
                "-oPasswordAuthentication=no",
                "-oIdentitiesOnly=yes",
                "-oIdentityFile=none",
                "-oIdentityAgent=none",
                "-i",
            ])
            .arg(path);
        }
        SshIdentity::System => {
            cmd.arg("-oPasswordAuthentication=no");
        }
    }
    if loc.auth.password.is_empty() {
        cmd.arg("-oBatchMode=yes");
    } else {
        ask = Some(askpass::Relay::start(&mut cmd, loc.auth.clone())?);
    }
    if !loc.auth.user.is_empty() {
        cmd.arg("-l").arg(&loc.auth.user);
    }
    cmd.args(["-s", name, "sftp"]);
    Ok(SessionCommand {
        cmd,
        _pin: pin,
        _ask: ask,
    })
}
