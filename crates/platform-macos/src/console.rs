use std::{
    cell::RefCell,
    fs::File,
    io::{self, Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{
            net::UnixStream,
            process::{CommandExt, ExitStatusExt},
        },
    },
    path::Path,
    process::{Child, Command},
    ptr,
};
use xfm_platform::{Console, ConsoleSession, TerminalKind};

fn checked(result: libc::c_int) -> io::Result<()> {
    if result < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn size(cols: u16, rows: u16) -> libc::winsize {
    libc::winsize {
        ws_row: rows,
        ws_col: cols,
        ws_xpixel: 0,
        ws_ypixel: 0,
    }
}

struct Instance {
    child: RefCell<Child>,
    master: File,
    _shutdown: UnixStream,
}

impl Console for Instance {
    fn resize(&self, cols: u16, rows: u16) -> io::Result<()> {
        let dimensions = size(cols, rows);
        // master 在整个 ioctl 期间有效, 内核只读取本次传入的窗口尺寸
        checked(unsafe { libc::ioctl(self.master.as_raw_fd(), libc::TIOCSWINSZ, &dimensions) })
    }
    fn exit_code(&self) -> io::Result<Option<u32>> {
        Ok(self.child.borrow_mut().try_wait()?.map(|s| {
            s.code()
                .unwrap_or_else(|| 128 + s.signal().unwrap_or_default()) as u32
        }))
    }
}
impl Drop for Instance {
    fn drop(&mut self) {
        // 控制线程拥有子进程, 在回收前仅通知这个 PTY 中的前台进程组
        let child = self.child.get_mut();
        if let Ok(None) = child.try_wait() {
            let pid = child.id() as libc::pid_t;
            // 子进程已 setsid, 未回收的 PID 不会被其他会话复用
            unsafe {
                let group = libc::tcgetpgrp(self.master.as_raw_fd());
                if group > 1 && group != pid && libc::getsid(group) == pid {
                    libc::killpg(group, libc::SIGHUP);
                }
                libc::kill(pid, libc::SIGHUP);
            }
            for _ in 0..10 {
                if matches!(child.try_wait(), Ok(Some(_))) {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

// 主端使用非阻塞 I/O. 即使孙进程仍持有从端, 关闭控制端也能唤醒两个工作线程
struct Stream {
    master: File,
    shutdown: UnixStream,
}
impl Stream {
    fn ready(&self, events: libc::c_short) -> io::Result<bool> {
        let mut fds = [
            libc::pollfd {
                fd: self.master.as_raw_fd(),
                events,
                revents: 0,
            },
            libc::pollfd {
                fd: self.shutdown.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        // 两个 fd 都归当前线程持有, poll 只写入本地数组
        checked(unsafe { libc::poll(fds.as_mut_ptr(), 2, -1) })?;
        Ok(fds[1].revents == 0)
    }
}
impl Read for Stream {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        while self.ready(libc::POLLIN)? {
            match self.master.read(b) {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => continue,
                Err(e) if e.raw_os_error() == Some(libc::EIO) => return Ok(0),
                r => return r,
            }
        }
        Ok(0)
    }
}
impl Write for Stream {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        while self.ready(libc::POLLOUT)? {
            match self.master.write(b) {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => continue,
                r => return r,
            }
        }
        Err(io::ErrorKind::BrokenPipe.into())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(super) fn start(
    dir: &Path,
    kind: TerminalKind,
    cols: u16,
    rows: u16,
) -> io::Result<ConsoleSession> {
    let (mut master, mut slave) = (-1, -1);
    let mut dimensions = size(cols, rows);
    // openpty 成功后两个描述符各转交给一个 File, 此后所有错误路径由 RAII 关闭
    let (master, slave) = unsafe {
        checked(libc::openpty(
            &mut master,
            &mut slave,
            ptr::null_mut(),
            ptr::null_mut(),
            &mut dimensions,
        ))?;
        (File::from_raw_fd(master), File::from_raw_fd(slave))
    };
    // 只设置当前持有的描述符, 不改变从端的阻塞方式
    unsafe {
        for fd in [master.as_raw_fd(), slave.as_raw_fd()] {
            checked(libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC))?;
        }
        let flags = libc::fcntl(master.as_raw_fd(), libc::F_GETFL);
        checked(flags)?;
        checked(libc::fcntl(
            master.as_raw_fd(),
            libc::F_SETFL,
            flags | libc::O_NONBLOCK,
        ))?;
    }
    let (shutdown, listener) = UnixStream::pair()?;
    let input = Stream {
        master: master.try_clone()?,
        shutdown: listener.try_clone()?,
    };
    let output = Stream {
        master: master.try_clone()?,
        shutdown: listener,
    };
    let mut cmd = match kind {
        TerminalKind::Zsh => {
            let mut c = Command::new("/bin/zsh");
            c.args(["-f", "-i"]).env("PS1", "zsh %~ %# ");
            c
        }
        TerminalKind::Bash => {
            let mut c = Command::new("/bin/bash");
            c.args(["--noprofile", "--norc", "-i"])
                .env("PS1", r"bash \w \$ ");
            c
        }
    };
    cmd.current_dir(dir)
        .env("TERM", "xterm-256color")
        .env("LANG", "en_US.UTF-8")
        .env("HISTFILE", "/dev/null")
        .env_remove("PROMPT_COMMAND")
        .env_remove("ZDOTDIR")
        .stdin(slave.try_clone()?)
        .stdout(slave.try_clone()?)
        .stderr(slave);
    // 标准输入已经指向从端. fork 到 exec 之间仅调用系统接口, 不分配内存或获取锁
    unsafe {
        cmd.pre_exec(|| {
            checked(libc::setsid())?;
            checked(libc::ioctl(0, libc::c_ulong::from(libc::TIOCSCTTY), 0))
        });
    }
    let child = cmd.spawn()?;
    Ok(ConsoleSession {
        control: Box::new(Instance {
            child: RefCell::new(child),
            master,
            _shutdown: shutdown,
        }),
        input: Box::new(input),
        output: Box::new(output),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        sync::mpsc,
        thread,
        time::{Duration, Instant},
    };

    fn wait_for_output(rx: &mpsc::Receiver<Vec<u8>>, marker: &str) {
        let limit = Instant::now() + Duration::from_secs(8);
        let mut bytes = Vec::new();
        loop {
            bytes.extend(
                rx.recv_timeout(limit.saturating_duration_since(Instant::now()))
                    .expect("PTY 输出超时"),
            );
            if String::from_utf8_lossy(&bytes).contains(marker) {
                return;
            }
        }
    }

    #[test]
    fn interactive_shells_resize_and_exit() {
        let dir = std::env::temp_dir().join(format!("xfm-pty 中文 'x' {}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        for kind in [TerminalKind::Zsh, TerminalKind::Bash] {
            let ConsoleSession {
                mut input,
                mut output,
                control,
            } = start(&dir, kind, 100, 24).unwrap();
            let (tx, rx) = mpsc::channel();
            let read = thread::spawn(move || {
                let mut bytes = [0; 4096];
                while let Ok(n) = output.read(&mut bytes) {
                    if n == 0 || tx.send(bytes[..n].to_vec()).is_err() {
                        break;
                    }
                }
            });
            // 标记由 shell 拼出, 不会把键入回显误判为执行成功
            input
                .write_all(
                    "test -t 0 && test -t 1 && printf 'XFM_%s:%s\\n' 就绪 \"$PWD\"\r".as_bytes(),
                )
                .unwrap();
            wait_for_output(&rx, &format!("xfm-pty 中文 'x' {}", std::process::id()));
            control.resize(83, 17).unwrap();
            input.write_all(b"test -d \"./../$(basename \"$PWD\")\" && printf 'XFM_%s:%s\\n' SIZE \"$(stty size)\"\r").unwrap();
            wait_for_output(&rx, "XFM_SIZE:17 83");
            input.write_all(b"exit 7\r").unwrap();
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                if let Some(code) = control.exit_code().unwrap() {
                    assert_eq!(code, 7);
                    break;
                }
                assert!(Instant::now() < deadline);
                thread::sleep(Duration::from_millis(20));
            }
            drop(control);
            read.join().unwrap();
        }
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn closing_control_wakes_blocked_reader() {
        let ConsoleSession {
            control,
            mut output,
            mut input,
        } = start(&std::env::temp_dir(), TerminalKind::Zsh, 100, 24).unwrap();
        let (tx, rx) = mpsc::channel();
        let read = thread::spawn(move || {
            let mut bytes = [0; 4096];
            while let Ok(n) = output.read(&mut bytes) {
                if n == 0 {
                    break;
                }
                tx.send(bytes[..n].to_vec()).unwrap();
            }
        });
        input
            .write_all(b"printf 'XFM_%s\\n' RUNNING; sleep 5\r")
            .unwrap();
        wait_for_output(&rx, "XFM_RUNNING");
        drop(control);
        let deadline = Instant::now() + Duration::from_secs(2);
        while !read.is_finished() {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(20));
        }
        read.join().unwrap();
    }
}
