use super::*;
use ring::aead::{Aad, CHACHA20_POLY1305, LessSafeKey, Nonce, UnboundKey};

fn channel_key(bytes: &[u8]) -> io::Result<LessSafeKey> {
    UnboundKey::new(&CHACHA20_POLY1305, bytes)
        .map(LessSafeKey::new)
        .map_err(|_| invalid())
}
use ring::rand::{SecureRandom, SystemRandom};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use zeroize::Zeroizing;

const CHANNEL: &str = "XFM_SSH_ASKPASS_V1";

// 子进程只继承随机的一次性通道标识和通道密钥. 不把密码或私钥口令写入文件, 参数或环境变量
pub(super) struct Relay {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl Drop for Relay {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Relay {
    pub(super) fn start(cmd: &mut Command, auth: Arc<Login>) -> io::Result<Self> {
        let exe = std::env::current_exe()?;
        #[cfg(windows)]
        {
            // Windows OpenSSH 对非 ASCII 的绝对 askpass 路径处理不一致, 从当前程序目录显式启动
            cmd.current_dir(exe.parent().ok_or_else(invalid)?).env(
                "SSH_ASKPASS",
                Path::new(".").join(exe.file_name().ok_or_else(invalid)?),
            );
        }
        #[cfg(target_os = "macos")]
        cmd.env("SSH_ASKPASS", exe);
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        listener.set_nonblocking(true)?;
        let mut nonce = [0; 64];
        SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_| io::ErrorKind::Other)?;
        let tag = STANDARD_NO_PAD.encode(nonce);
        // 每次仅封装一条消息, 独立随机密钥不跨连接复用, 本机回环不传明文
        let mut packet = Zeroizing::new(auth.password.as_bytes().to_vec());
        channel_key(&nonce[32..])?
            .seal_in_place_append_tag(
                Nonce::assume_unique_for_key([0; 12]),
                Aad::empty(),
                &mut *packet,
            )
            .map_err(|_| invalid())?;
        let kind = if matches!(
            auth.ssh.as_ref().map(|o| &o.identity),
            Some(SshIdentity::Password)
        ) {
            "password"
        } else {
            "key"
        };
        cmd.env("SSH_ASKPASS_REQUIRE", "force")
            .env("DISPLAY", "xfm")
            .env(
                CHANNEL,
                format!("{}:{kind}:{tag}", listener.local_addr()?.port()),
            );
        let stop = Arc::new(AtomicBool::new(false));
        let done = stop.clone();
        let thread = std::thread::Builder::new()
            .name("xfm-sftp-login".into())
            .spawn(move || {
                let start = Instant::now();
                while !done.load(Ordering::Acquire) && start.elapsed() < Duration::from_secs(25) {
                    match listener.accept() {
                        Ok((mut stream, _)) => {
                            let mut token = [0; 32];
                            if stream
                                .set_read_timeout(Some(Duration::from_millis(500)))
                                .is_ok()
                                && stream.read_exact(&mut token).is_ok()
                                && token == nonce[..32]
                            {
                                let _ = stream.write_all(&packet);
                                break;
                            }
                        }
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(15))
                        }
                        Err(_) => break,
                    }
                }
            })?;
        Ok(Self {
            stop,
            thread: Some(thread),
        })
    }
}
pub fn run_askpass() -> Option<i32> {
    let raw = std::env::var_os(CHANNEL)?;
    Some(if answer(raw.to_str()?).is_ok() { 0 } else { 1 })
}
fn answer(raw: &str) -> io::Result<()> {
    let mut parts = raw.split(':');
    let port = parts
        .next()
        .and_then(|p| p.parse::<u16>().ok())
        .ok_or_else(invalid)?;
    let prompt = std::env::args_os().nth(1).ok_or_else(invalid)?;
    let prompt = prompt.to_string_lossy();
    match parts.next() {
        Some("password") if prompt.trim_end().ends_with("'s password:") => {}
        Some("key") if prompt.starts_with("Enter passphrase for key ") => {}
        _ => return Err(invalid()),
    }
    let nonce = STANDARD_NO_PAD
        .decode(parts.next().ok_or_else(invalid)?)
        .map_err(|_| invalid())?;
    if nonce.len() != 64 || parts.next().is_some() {
        return Err(invalid());
    }
    let mut stream =
        TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, port).into(), Duration::from_secs(2))?;
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    stream.write_all(&nonce[..32])?;
    let mut secret = Zeroizing::new(Vec::new());
    stream.take(1041).read_to_end(&mut secret)?;
    let secret = channel_key(&nonce[32..])?
        .open_in_place(
            Nonce::assume_unique_for_key([0; 12]),
            Aad::empty(),
            &mut secret,
        )
        .map_err(|_| invalid())?;
    if secret.is_empty() || secret.len() > 1024 {
        return Err(invalid());
    }
    let mut out = io::stdout().lock();
    out.write_all(secret)?;
    out.write_all(b"\n")?;
    out.flush()
}

#[test]
#[ignore = "指定本次构建的 XFM 验证一次性凭据通道"]
fn temporary_sftp_askpass() {
    let exe = std::env::var_os("XFM_TEST_EXECUTABLE").unwrap();
    let password = "fixture's password:";
    let phrase = "Enter passphrase for key 'fixture':";
    for (identity, valid, wrong) in [
        (SshIdentity::Password, password, phrase),
        (SshIdentity::PrivateKey("fixture".into()), phrase, password),
    ] {
        let auth = Arc::new(Login {
            user: "fixture".into(),
            password: "fixture-only".into(),
            ssh: Some(SshOptions {
                identity,
                host_key: String::new(),
            }),
        });
        let mut cmd = Command::new(&exe);
        let _relay = Relay::start(&mut cmd, auth).unwrap();
        let run = |prompt: &str| {
            let mut helper = Command::new(&exe);
            helper.envs(cmd.get_envs().filter_map(|(k, v)| v.map(|v| (k, v))));
            helper.arg(prompt).output().unwrap()
        };
        let refused = run(wrong);
        assert!(!refused.status.success() && refused.stdout.is_empty());
        let accepted = run(valid);
        assert!(accepted.status.success() && accepted.stdout == b"fixture-only\n");
        drop(_relay);
        let replay = run(valid);
        assert!(!replay.status.success() && replay.stdout.is_empty());
    }
}
