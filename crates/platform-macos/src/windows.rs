//! 仅父子进程共享匿名本地套接字, 原窗口等到子窗口完成目录读取才允许关页
use super::*;
use std::{
    io::{Read, Write},
    os::{
        fd::{AsFd, OwnedFd},
        unix::net::UnixStream,
    },
    sync::Mutex,
    time::Duration,
};
use xfm_core::TabTransfer;
static PENDING: Mutex<Option<UnixStream>> = Mutex::new(None);

pub fn launch_window(cmd: &mut Command) -> io::Result<()> {
    let mut child = cmd.spawn()?;
    std::thread::Builder::new()
        .name("xfm-window-wait".into())
        .spawn(move || {
            if let Err(e) = child.wait() {
                eprintln!("XFM window: {e}")
            }
        })?;
    Ok(())
}
pub(super) fn detach(path: &Path, data: &[u8]) -> io::Result<()> {
    let (mut parent, child) = UnixStream::pair()?;
    parent.set_write_timeout(Some(Duration::from_secs(5)))?;
    parent.set_read_timeout(Some(Duration::from_secs(15)))?;
    launch_window(
        Command::new(std::env::current_exe()?)
            .arg("--detach-tab")
            .arg(path)
            .stdin(OwnedFd::from(child)),
    )?;
    parent.write_all(data)?;
    parent.shutdown(std::net::Shutdown::Write)?;
    let mut ack = [0; 1];
    parent.read_exact(&mut ack)?;
    if ack != [1] {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(())
}
pub fn receive_tab(path: &Path) -> io::Result<TabTransfer> {
    let mut channel = UnixStream::from(io::stdin().as_fd().try_clone_to_owned()?);
    channel.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut data = Vec::new();
    (&mut channel)
        .take(TabTransfer::MAX_BYTES + 1)
        .read_to_end(&mut data)?;
    let tab = TabTransfer::decode(&data, path).ok_or(io::ErrorKind::InvalidData)?;
    channel.set_nonblocking(true)?;
    *PENDING.lock().map_err(|_| io::ErrorKind::Other)? = Some(channel);
    Ok(tab)
}
pub(super) fn ready() {
    if let Ok(mut lock) = PENDING.lock()
        && let Some(mut stream) = lock.take()
        && let Err(e) = stream.write_all(&[1])
    {
        eprintln!("XFM handoff: {e}")
    }
}
