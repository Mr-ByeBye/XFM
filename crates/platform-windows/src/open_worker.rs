//! Shell 扩展和关联处理程序可能在调用进程内运行. 将它们放在短命子进程中,
//! 不让阻塞的扩展占用主进程的锁. 不使用命令解释器, 不向命令行写入文件名.
use std::{
    ffi::OsString,
    io::{self, ErrorKind, Read, Write},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        io::AsRawHandle,
        process::CommandExt,
    },
    path::Path,
    process::{Child, Command, Stdio},
    thread,
    time::Duration,
};
use windows::{
    Win32::{
        Foundation::{HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT},
        System::{
            Com::{
                COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
            },
            Threading::{CREATE_NO_WINDOW, WaitForSingleObject},
        },
        UI::{
            Shell::{SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW},
            WindowsAndMessaging::SW_SHOWNORMAL,
        },
    },
    core::{PCWSTR, w},
};
use xfm_core::tr;

const FLAG: &str = "--xfm-private-open-worker";
const TIMEOUT: Duration = Duration::from_secs(60);
// 区分正常转交,启动了不支持协议的旧程序,崩溃和用户取消.
const REPLY: i32 = 0x58460000;
const MAX_PATH_UNITS: usize = 32_766;

pub(super) fn encode(path: &Path) -> io::Result<Vec<u8>> {
    let name: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .take(MAX_PATH_UNITS + 1)
        .collect();
    if !path.is_absolute() || name.contains(&0) || name.len() > MAX_PATH_UNITS {
        return Err(ErrorKind::InvalidInput.into());
    }
    let mut bytes = (name.len() as u16).to_le_bytes().to_vec();
    bytes.extend(name.into_iter().flat_map(u16::to_le_bytes));
    Ok(bytes)
}

pub(super) fn decode(mut input: impl Read) -> io::Result<Vec<u16>> {
    let mut len = [0; 2];
    input.read_exact(&mut len)?;
    let len = u16::from_le_bytes(len) as usize;
    if len == 0 || len > MAX_PATH_UNITS {
        return Err(ErrorKind::InvalidInput.into());
    }
    let mut data = vec![0; len * 2];
    input.read_exact(&mut data)?;
    let mut name: Vec<_> = data
        .as_chunks::<2>()
        .0
        .iter()
        .map(|u| u16::from_le_bytes(*u))
        .collect();
    if name.contains(&0) || !Path::new(&OsString::from_wide(&name)).is_absolute() {
        return Err(ErrorKind::InvalidInput.into());
    }
    name.push(0);
    Ok(name)
}

fn shell(path: &[u16]) -> windows::core::Result<()> {
    let mut request = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC,
        lpVerb: w!("open"),
        lpFile: PCWSTR(path.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // 单独的 STA 主线程没有长期消息循环. 在 UTF-16 缓冲区存活期间完成转交,
    // 不请求目标程序进程句柄, 也不等待编辑器退出.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).ok()?;
        let result = ShellExecuteExW(&mut request);
        CoUninitialize();
        result
    }
}

/// 早于加载会话,单实例转发及 GPUI 启动. 仅接受匿名管道中的一个绝对路径.
pub fn run_if_requested() -> Option<i32> {
    let mut args = std::env::args_os().skip(1);
    if args.next().is_none_or(|arg| arg != FLAG) {
        return None;
    }
    if args.next().is_some() {
        return Some(REPLY | 87);
    }
    crate::worker_ready();
    let Ok(path) = decode(io::stdin().lock()) else {
        return Some(REPLY | 87);
    };
    Some(match shell(&path) {
        Ok(()) => REPLY,
        Err(error) => {
            let code = error.code().0 as u32;
            let reason = if code >> 16 == 0x8007 {
                (code & 0xffff).max(1)
            } else {
                31
            };
            REPLY | reason as i32
        }
    })
}

fn interpret(code: Option<i32>) -> io::Result<()> {
    match code {
        Some(REPLY) => Ok(()),
        Some(n) if n & !0xffff == REPLY => Err(io::Error::from_raw_os_error(n & 0xffff)),
        _ => Err(io::Error::other(tr("文件打开进程异常退出, 请检查默认应用"))),
    }
}

fn wait(child: &mut Child, limit: Duration) -> io::Result<()> {
    // 句柄由 child 持有直至等待结束. 超时时只回收本次的转交进程, 不碰用户的应用.
    let status = unsafe {
        WaitForSingleObject(
            HANDLE(child.as_raw_handle()),
            limit.as_millis().min(u32::MAX as u128 - 1) as u32,
        )
    };
    if status == WAIT_OBJECT_0 {
        return interpret(child.wait()?.code());
    }
    let error = if status == WAIT_TIMEOUT {
        io::Error::new(
            ErrorKind::TimedOut,
            tr("等待 Windows 打开文件超时, 请先检查默认应用是否已打开"),
        )
    } else {
        io::Error::last_os_error()
    };
    if let Some(status) = child.try_wait()? {
        return interpret(status.code());
    }
    if child.kill().is_ok() {
        child.wait()?;
    }
    Err(error)
}

pub(super) fn open(path: &Path) -> io::Result<()> {
    let data = encode(path)?;
    let mut child = Command::new(std::env::current_exe()?)
        .arg(FLAG)
        .creation_flags(CREATE_NO_WINDOW.0)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let mut input = child.stdin.take().ok_or(ErrorKind::BrokenPipe)?;
    // 长路径可能超过匿名管道缓冲区. 子进程初始化卡住时写入也必须受同一超时保护.
    let writer = thread::Builder::new()
        .name("xfm-open-input".into())
        .spawn(move || input.write_all(&data))?;
    wait(&mut child, TIMEOUT)?;
    writer
        .join()
        .map_err(|_| io::Error::other(tr("Windows Shell 打开线程异常退出")))?
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn open_request_preserves_native_paths_without_command_parsing() {
        for path in [
            r"D:\文件夹\A & B %1 (中文).txt",
            r"\\host\share\test.txt",
            r"\\?\D:\A\文件.txt",
        ] {
            let packet = encode(Path::new(path)).unwrap();
            let mut expected: Vec<_> = path.encode_utf16().collect();
            expected.push(0);
            assert_eq!(decode(&packet[..]).unwrap(), expected);
            assert!(decode(&packet[..packet.len() - 1]).is_err());
        }
        let odd = OsString::from_wide(&[67, 58, 92, 0xd800, 46, 116, 120, 116]);
        assert_eq!(
            decode(&encode(Path::new(&odd)).unwrap()[..]).unwrap()[3],
            0xd800
        );
        for bad in [
            "",
            "test.txt",
            "D:relative",
            "D:\\x\0y",
            "https://example.invalid",
        ] {
            assert!(encode(Path::new(bad)).is_err());
        }
        assert!(decode(&[0xff, 0xff][..]).is_err());
        assert!(decode(&[2, 0, 65, 0, 0, 0][..]).is_err());
    }

    #[test]
    fn wrong_version_crash_or_shell_error_is_not_success() {
        assert!(interpret(Some(REPLY)).is_ok());
        for code in [None, Some(0), Some(1), Some(0xc0000005u32 as i32)] {
            assert!(interpret(code).is_err());
        }
        assert_eq!(
            interpret(Some(REPLY | 5)).unwrap_err().kind(),
            ErrorKind::PermissionDenied
        );
    }

    #[test]
    fn unresponsive_handoff_is_reaped_without_reopening_the_file() {
        // 只挂起自己的测试副本, 不调用关联应用.
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "open_worker::tests::stall_for_timeout",
                "--ignored",
            ])
            .creation_flags(CREATE_NO_WINDOW.0)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        assert_eq!(
            wait(&mut child, Duration::from_millis(240))
                .unwrap_err()
                .kind(),
            ErrorKind::TimedOut
        );
        assert!(child.try_wait().unwrap().is_some());
    }

    #[test]
    #[ignore = "仅由超时测试的子进程调用"]
    fn stall_for_timeout() {
        thread::sleep(Duration::from_secs(8));
    }
}
