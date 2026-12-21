use std::{
    io,
    mem::size_of,
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::Path,
};
use windows::{
    Win32::{
        Foundation::{HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT},
        System::{Console::*, JobObjects::*, Threading::*},
    },
    core::{PCWSTR, PWSTR},
};
use xfm_platform::{Console, ConsoleSession, TerminalKind};

struct Pseudo(HPCON);
impl Drop for Pseudo {
    fn drop(&mut self) {
        // SAFETY: 句柄只由当前工作线程持有, 关闭时输出管道仍在排空
        unsafe { ClosePseudoConsole(self.0) }
    }
}
struct Instance {
    // 先关闭作业以终止整个进程树, 再关闭控制台和进程句柄
    _job: OwnedHandle,
    console: Pseudo,
    process: OwnedHandle,
}
struct Attributes(LPPROC_THREAD_ATTRIBUTE_LIST);
impl Drop for Attributes {
    fn drop(&mut self) {
        // SAFETY: 仅构造已初始化的列表, 存储在外层作用域
        unsafe { DeleteProcThreadAttributeList(self.0) }
    }
}
fn size(cols: u16, rows: u16) -> COORD {
    COORD {
        X: cols.clamp(2, 500) as i16,
        Y: rows.clamp(2, 200) as i16,
    }
}
impl Console for Instance {
    fn resize(&self, cols: u16, rows: u16) -> io::Result<()> {
        // SAFETY: 控制台在借用期间有效
        unsafe { ResizePseudoConsole(self.console.0, size(cols, rows))? };
        Ok(())
    }
    fn exit_code(&self) -> io::Result<Option<u32>> {
        let handle = HANDLE(self.process.as_raw_handle());
        // SAFETY: 进程句柄由 self 持有, 输出参数可写
        unsafe {
            match WaitForSingleObject(handle, 0) {
                WAIT_TIMEOUT => Ok(None),
                WAIT_OBJECT_0 => {
                    let mut code = 0;
                    GetExitCodeProcess(handle, &mut code)?;
                    Ok(Some(code))
                }
                _ => Err(io::Error::last_os_error()),
            }
        }
    }
}

pub(super) fn start(
    dir: &Path,
    kind: TerminalKind,
    cols: u16,
    rows: u16,
) -> io::Result<ConsoleSession> {
    if !dir.is_absolute() || !dir.is_dir() {
        return Err(io::Error::other(xfm_core::tr("终端目录不可用")));
    }
    let (program, arg) = super::terminal::program(dir, kind)?;
    // 内嵌会话不加载用户启动脚本, 以免额外命令改变工作目录
    let arg = if kind == TerminalKind::PowerShell {
        "-NoProfile -NoLogo"
    } else {
        arg
    };
    let mut cmd: Vec<u16> = format!("\"{}\" {arg}", program.display())
        .encode_utf16()
        .chain([0])
        .collect();
    let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
    let cwd = wide(dir);
    let exe = wide(&program);
    let (stdin, input) = io::pipe()?;
    let (output, stdout) = io::pipe()?;
    // SAFETY: 匿名管道的控制台端在创建期间有效, 返回句柄各自交给唯一的 RAII 所有者
    let console = Pseudo(unsafe {
        CreatePseudoConsole(
            size(cols, rows),
            HANDLE(stdin.as_raw_handle()),
            HANDLE(stdout.as_raw_handle()),
            0,
        )?
    });
    drop((stdin, stdout));
    // SAFETY: 非继承作业, 句柄仅交给 OwnedHandle 一次. 进程启动时即加入作业, 无挂起子进程窗口
    let job = unsafe { OwnedHandle::from_raw_handle(CreateJobObjectW(None, PCWSTR::null())?.0) };
    let job_handle = HANDLE(job.as_raw_handle());
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    let mut bytes = 0;
    // SAFETY: 限制结构大小正确. 第一次空指针调用只查询属性列表所需空间
    unsafe {
        SetInformationJobObject(
            job_handle,
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of_val(&limits) as u32,
        )?;
        let _ = InitializeProcThreadAttributeList(None, 2, None, &mut bytes);
    }
    if bytes == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut storage = vec![0usize; bytes.div_ceil(size_of::<usize>())];
    let list = LPPROC_THREAD_ATTRIBUTE_LIST(storage.as_mut_ptr().cast());
    // SAFETY: storage 按指针对齐, 两个属性值与列表一直存活到 CreateProcessW 返回
    unsafe { InitializeProcThreadAttributeList(Some(list), 2, None, &mut bytes)? };
    let _attributes = Attributes(list);
    let mut startup = STARTUPINFOEXW::default();
    startup.StartupInfo.cb = size_of_val(&startup) as u32;
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    startup.lpAttributeList = list;
    let mut info = PROCESS_INFORMATION::default();
    // SAFETY: HPCON 属性直接传值, 作业列表传句柄数组地址. 所有 UTF-16 参数均 NUL 结尾,
    // 命令行缓冲区可写, 不继承应用句柄, 工作目录独立传入
    let process = unsafe {
        UpdateProcThreadAttribute(
            list,
            0,
            PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
            Some(console.0.0 as *const _),
            size_of::<HPCON>(),
            None,
            None,
        )?;
        UpdateProcThreadAttribute(
            list,
            0,
            PROC_THREAD_ATTRIBUTE_JOB_LIST as usize,
            Some((&raw const job_handle).cast()),
            size_of::<HANDLE>(),
            None,
            None,
        )?;
        CreateProcessW(
            PCWSTR(exe.as_ptr()),
            Some(PWSTR(cmd.as_mut_ptr())),
            None,
            None,
            false,
            EXTENDED_STARTUPINFO_PRESENT,
            None,
            PCWSTR(cwd.as_ptr()),
            &startup.StartupInfo,
            &mut info,
        )?;
        drop(OwnedHandle::from_raw_handle(info.hThread.0));
        OwnedHandle::from_raw_handle(info.hProcess.0)
    };
    Ok(ConsoleSession {
        control: Box::new(Instance {
            _job: job,
            console,
            process,
        }),
        input: Box::new(input),
        output: Box::new(output),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        thread,
        time::{Duration, Instant},
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessHandleCount};
    fn handles() -> u32 {
        let mut n = 0;
        // SAFETY: 当前进程有效, n 在调用期间可写
        unsafe { GetProcessHandleCount(GetCurrentProcess(), &mut n).unwrap() };
        n
    }
    #[test]
    #[ignore = "运行真实 ConPTY, 需单独运行以测量句柄数"]
    fn lifecycle() {
        let tmp = tempfile::Builder::new()
            .prefix("XFM 中文 & ")
            .tempdir()
            .unwrap();
        std::fs::File::create_new(tmp.path().join("fixture")).unwrap();
        assert!(start(&tmp.path().join("missing"), TerminalKind::Cmd, 80, 24).is_err());
        let mut before = 0;
        for i in 0..14 {
            let ps = i % 2 == 1;
            let kind = if ps {
                TerminalKind::PowerShell
            } else {
                TerminalKind::Cmd
            };
            let t = Instant::now();
            let ConsoleSession {
                mut input,
                mut output,
                control,
            } = start(tmp.path(), kind, 100, 24).unwrap();
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            let read = thread::spawn(move || {
                let mut parser =
                    vt100::Parser::new(24u16.try_into().unwrap(), 100u16.try_into().unwrap(), 256);
                let mut buf = [0; 4096];
                let mut marker = "XFM_READY";
                while let Ok(n) = output.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    parser.process(&buf[..n]);
                    if !marker.is_empty()
                        && parser
                            .screen()
                            .contents()
                            .lines()
                            .any(|line| line.trim() == marker)
                    {
                        let _ = tx.try_send(parser.screen().scrollback_len());
                        if marker == "XFM_READY" {
                            marker = "XFM_DONE";
                            parser.set_size(18u16.try_into().unwrap(), 86u16.try_into().unwrap());
                        } else {
                            marker = "";
                        }
                    }
                }
            });
            let probe = if ps {
                "if (Test-Path -LiteralPath './fixture') { 'XFM_' + 'READY' }\r"
            } else {
                "if exist fixture echo XFM_READY\r"
            };
            input.write_all(probe.as_bytes()).unwrap();
            rx.recv_timeout(Duration::from_secs(12)).unwrap();
            let elapsed = t.elapsed();
            control.resize(86, 18).unwrap();
            if i < 12 {
                let bulk = if ps {
                    "1..400 | ForEach-Object { $_ }; 'XFM_' + 'DONE'\r"
                } else {
                    "for /L %i in (1,1,400) do @echo %i\recho XFM_DONE\r"
                };
                input.write_all(bulk.as_bytes()).unwrap();
                assert_eq!(rx.recv_timeout(Duration::from_secs(12)).unwrap(), 256);
            }
            if i < 12 {
                input.write_all(b"exit 7\r").unwrap();
                while control.exit_code().unwrap().is_none() {
                    assert!(t.elapsed() < Duration::from_secs(18));
                    thread::sleep(Duration::from_millis(10));
                }
                assert_eq!(control.exit_code().unwrap(), Some(7));
            } else {
                input
                    .write_all(if ps {
                        b"Start-Sleep 30\r"
                    } else {
                        b"timeout /t 30\r"
                    })
                    .unwrap();
                thread::sleep(Duration::from_millis(250));
            }
            drop(control);
            drop(input);
            read.join().unwrap();
            let now = handles();
            println!(
                "session {i} ready {elapsed:?} handles {now} closed {:?}",
                t.elapsed()
            );
            assert!(t.elapsed() < Duration::from_secs(20));
            if i == 1 {
                before = now;
            }
        }
        assert!(handles() <= before + 2);
    }
}
