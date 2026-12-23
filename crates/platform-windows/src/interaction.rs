//! 交互式窗口和剪贴板使用独立的一次性进程, 不占用图标服务, 不重放请求
use crate::{clipboard, receive::attachment, shell_worker::Worker};
use std::{
    io::{self, ErrorKind, Read, Write},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use windows::Win32::System::Ole::{OleInitialize, OleUninitialize};
use xfm_platform::{ClipboardFiles, PasteData};

pub(crate) const PICKER: &str = "--xfm-picker";
const PASTE: &str = "--xfm-paste";
const TRAY: &str = "--xfm-tray";
const JUMP: &str = "--xfm-jump-list";

pub fn refresh_jump_list() {
    let labels = ["首页", "此电脑", "回收站"].map(xfm_core::tr);
    // request 统一记录失败或超时, 不重试写入
    let _ = request(JUMP, labels.join("\n").as_bytes(), 5);
}
const LIMIT: usize = 64 * 1024 * 1024 + 1024;

fn read(input: &mut impl Read) -> io::Result<Vec<u8>> {
    let mut size = [0; 4];
    input.read_exact(&mut size)?;
    let n = u32::from_le_bytes(size) as usize;
    if n > LIMIT {
        return Err(ErrorKind::InvalidData.into());
    }
    let mut data = vec![0; n];
    input.read_exact(&mut data)?;
    Ok(data)
}
fn write(out: &mut impl Write, data: &[u8]) -> io::Result<()> {
    if data.len() > LIMIT {
        return Err(ErrorKind::InvalidData.into());
    }
    out.write_all(&(data.len() as u32).to_le_bytes())?;
    out.write_all(data)?;
    out.flush()
}
pub(crate) fn exchange(
    input: &mut impl Write,
    output: &mut impl Read,
    frame: &[u8],
) -> io::Result<Vec<u8>> {
    write(input, frame)?;
    read(output)
}

fn request(flag: &'static str, data: &[u8], seconds: u64) -> io::Result<Vec<u8>> {
    let until = Instant::now() + Duration::from_secs(seconds);
    let result = Worker::start_for(flag).and_then(|p| p.exchange(data.to_vec(), until));
    if let Err(e) = &result {
        crate::diagnostics::failure(flag, e.kind())
    }
    result
}

fn exclusive<T>(busy: &AtomicBool, run: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    if busy.swap(true, Ordering::AcqRel) {
        return Err(ErrorKind::WouldBlock.into());
    }
    let result = run();
    busy.store(false, Ordering::Release);
    result
}
pub fn picker(data: &[u8]) -> io::Result<Vec<u8>> {
    static BUSY: AtomicBool = AtomicBool::new(false);
    // 用户可以长时间停留在选择器内, 主窗口保持可用
    exclusive(&BUSY, || request(PICKER, data, 86400))
}
pub(crate) fn tray(hwnd: isize, action: u8) -> io::Result<bool> {
    let mut data = vec![action];
    data.extend(hwnd.to_le_bytes());
    let result = request(TRAY, &data, 3)?;
    Ok(result == [1])
}
pub(crate) fn tray_message(hwnd: isize, action: u8, text: &str) -> io::Result<bool> {
    // 通知不能阻塞托盘的注册和隐藏队列, 多窗口同时完成时允许退回任务栏提示
    static BUSY: AtomicBool = AtomicBool::new(false);
    exclusive(&BUSY, || {
        let mut data = vec![action];
        data.extend(hwnd.to_le_bytes());
        data.extend(text.as_bytes());
        Ok(request(TRAY, &data, 3)? == [1])
    })
}
pub(crate) fn paste(
    content: bool,
    device: bool,
    sequence: u32,
    cancel: &AtomicBool,
) -> io::Result<(u32, PasteData)> {
    static BUSY: AtomicBool = AtomicBool::new(false);
    exclusive(&BUSY, || {
        let deadline = Instant::now() + Duration::from_secs(8);
        let mut request = vec![content as u8, device as u8];
        request.extend(sequence.to_le_bytes());
        let worker = Worker::start_for(PASTE)?;
        let response = worker.probe(request, deadline, cancel).inspect_err(|e| {
            if e.kind() != ErrorKind::Interrupted {
                crate::diagnostics::failure("paste", e.kind())
            }
        })?;
        let until = Instant::now() + Duration::from_secs(3600);
        decode(&response, || {
            // 每次只允许发送一个块. 取消或停滞时回收子进程, 不把整个文件放入管道缓冲区.
            let deadline = until.min(Instant::now() + Duration::from_secs(30));
            worker.probe(vec![NEXT], deadline, cancel)
        })
    })
}
pub fn text_sequence() -> Option<u32> {
    use windows::Win32::System::{
        DataExchange::IsClipboardFormatAvailable,
        Ole::{CF_HDROP, CF_UNICODETEXT},
    };
    // 只探测格式, 不获取延迟渲染的剪贴板内容
    unsafe {
        [CF_UNICODETEXT, CF_HDROP]
            .iter()
            .any(|id| IsClipboardFormatAvailable(id.0.into()).is_ok())
    }
    .then(clipboard::sequence)
}
pub fn read_text() -> Option<String> {
    let (seq, data) = paste(true, false, clipboard::sequence(), &AtomicBool::new(false)).ok()?;
    clipboard::check_sequence(seq, clipboard::sequence()).ok()?;
    match data {
        PasteData::Text(s) => Some(s),
        PasteData::Files(files) => Some(
            files
                .paths
                .iter()
                .map(|p| p.to_string_lossy())
                .collect::<Vec<_>>()
                .join("\n"),
        ),
        _ => None,
    }
}
const DESCRIPTORS: u8 = 11;
const BLOCK: u8 = 12;
const COMPLETE: u8 = 13;
const NEXT: u8 = 14;
const VIRTUAL_AVAILABLE: u8 = 15;

fn invalid_attachment(failure: xfm_platform::DropFailure) -> io::Error {
    use xfm_platform::DropFailure::*;
    io::Error::other(xfm_core::tr(match failure {
        Depth => "虚拟文件目录层级过深",
        Limit => "剪贴板文件超过 4096 项或 1 GiB, 请分批复制",
        Invalid => "剪贴板文件不完整或格式不受支持",
        Timeout => "剪贴板已更改, 请重新粘贴",
        Storage => "无法暂存剪贴板文件, 请检查临时目录和磁盘空间",
    }))
}
fn failed(raw: &[u8]) -> io::Error {
    io::Error::other(String::from_utf8_lossy(raw).into_owned())
}
fn decode(
    data: &[u8],
    mut next: impl FnMut() -> io::Result<Vec<u8>>,
) -> io::Result<(u32, PasteData)> {
    if let [10, raw @ ..] = data {
        return Err(failed(raw));
    }
    let [kind, a, b, c, d, raw @ ..] = data else {
        return Err(ErrorKind::InvalidData.into());
    };
    let sequence = u32::from_le_bytes([*a, *b, *c, *d]);
    let content = match *kind {
        0 if raw.is_empty() => PasteData::Empty,
        VIRTUAL_AVAILABLE if raw.is_empty() => PasteData::VirtualAvailable,
        1 | 2 => PasteData::Files(ClipboardFiles {
            paths: clipboard::decode(raw)?,
            cut: *kind == 2,
            sequence,
        }),
        tag @ 3..=7 => PasteData::Image(
            raw.to_vec(),
            ["png", "gif", "jpg", "svg", "bmp"][usize::from(tag - 3)],
        ),
        8 => PasteData::Text(String::from_utf8(raw.to_vec()).map_err(|_| ErrorKind::InvalidData)?),
        9 => {
            let selection = serde_json::from_slice(raw)?;
            PasteData::Device(Box::new(move || Ok(selection)))
        }
        DESCRIPTORS => {
            let items = attachment::manifest(raw).map_err(invalid_attachment)?;
            let mut staging = attachment::Staging::new(&items).map_err(invalid_attachment)?;
            loop {
                match next()?.as_slice() {
                    [BLOCK, bytes @ ..] => staging.append(bytes).map_err(invalid_attachment)?,
                    [COMPLETE] => break,
                    [10, error @ ..] => return Err(failed(error)),
                    _ => return Err(ErrorKind::InvalidData.into()),
                }
            }
            PasteData::Virtual(staging.finish(items).map_err(invalid_attachment)?)
        }
        _ => return Err(ErrorKind::InvalidData.into()),
    };
    Ok((sequence, content))
}

fn send_block(frame: &[u8]) -> io::Result<()> {
    write(&mut io::stdout().lock(), frame)?;
    if read(&mut io::stdin().lock())? != [NEXT] {
        return Err(ErrorKind::InvalidData.into());
    }
    Ok(())
}

fn virtual_files(raw: &[u8], sequence: u32) -> io::Result<Vec<u8>> {
    // 远程桌面常只给出 FileGroupDescriptorW 和按索引读取的 FileContents.
    // SAFETY: 此处只在隔离进程的 OLE STA 调用, 所有接口在 OleUninitialize 前释放.
    let items = attachment::manifest(raw).map_err(invalid_attachment)?;
    let object = unsafe { windows::Win32::System::Ole::OleGetClipboard()? };
    clipboard::check_sequence(sequence, clipboard::sequence())?;
    let mut header = vec![DESCRIPTORS];
    header.extend(sequence.to_le_bytes());
    header.extend_from_slice(raw);
    send_block(&header)?;
    let mut frame = Vec::new();
    attachment::pump(
        &object,
        &items,
        || sequence == clipboard::sequence(),
        |block| {
            frame.clear();
            frame.push(BLOCK);
            frame.extend_from_slice(block);
            send_block(&frame).map_err(|_| xfm_platform::DropFailure::Storage)
        },
    )
    .map_err(invalid_attachment)?;
    clipboard::check_sequence(sequence, clipboard::sequence())?;
    Ok(vec![COMPLETE])
}
fn snapshot(data: &[u8]) -> io::Result<Vec<u8>> {
    let [content, device, a, b, c, d] = data else {
        return Err(ErrorKind::InvalidInput.into());
    };
    let sequence = u32::from_le_bytes([*a, *b, *c, *d]);
    match clipboard::get(sequence) {
        Ok(files) => {
            let mut out = vec![if files.cut { 2 } else { 1 }];
            out.extend(files.sequence.to_le_bytes());
            out.extend(clipboard::encode(&files.paths)?);
            return Ok(out);
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    if *device != 0 {
        let shell = crate::receive::clipboard()
            .map_err(io::Error::from)
            .and_then(|source| source.map(|resolve| resolve()).transpose());
        if let Ok(Some(selection)) = &shell {
            let mut out = vec![9];
            out.extend(sequence.to_le_bytes());
            serde_json::to_writer(&mut out, selection)?;
            return Ok(out);
        }
        if let Some((seq, raw)) = clipboard::descriptors(sequence)? {
            return virtual_files(&raw, seq);
        }
        shell?;
    }
    if *content != 0 {
        let (seq, mut out) = clipboard::content(sequence)?;
        out.splice(1..1, seq.to_le_bytes());
        Ok(out)
    } else {
        let mut out = vec![if *device == 0 && clipboard::has_descriptors() {
            VIRTUAL_AVAILABLE
        } else {
            0
        }];
        out.extend(sequence.to_le_bytes());
        Ok(out)
    }
}

pub fn run_if_requested(dialog: fn(&[u8]) -> io::Result<Vec<u8>>) -> bool {
    let Some(flag) = std::env::args_os()
        .nth(1)
        .and_then(|s| s.into_string().ok())
        .filter(|s| matches!(s.as_str(), PICKER | PASTE | TRAY | JUMP))
    else {
        return false;
    };
    crate::worker_ready();
    let Ok(data) = read(&mut io::stdin().lock()) else {
        return true;
    };
    // 仅子进程的主线程初始化 OLE, 返回前所有 COM 对象已释放
    if unsafe { OleInitialize(None) }.is_err() {
        return true;
    }
    let result = match flag.as_str() {
        PICKER => dialog(&data),
        PASTE => snapshot(&data).or_else(|e| {
            let mut out = vec![10];
            out.extend(e.to_string().as_bytes());
            Ok(out)
        }),
        TRAY => crate::tray::notify(&data),
        JUMP => crate::jump_list::commit(&data).map(|_| Vec::new()),
        _ => Err(ErrorKind::InvalidInput.into()),
    };
    if let Ok(out) = result {
        let _ = write(&mut io::stdout().lock(), &out);
    }
    unsafe { OleUninitialize() };
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::Shell::{FD_ATTRIBUTES, FD_FILESIZE, FILEDESCRIPTORW};
    fn descriptor(names: &[(&str, Option<u64>)]) -> Vec<u8> {
        let mut data = vec![DESCRIPTORS, 29, 0, 0, 0];
        data.extend((names.len() as u32).to_le_bytes());
        for &(name, size) in names {
            let mut record = vec![0; size_of::<FILEDESCRIPTORW>()];
            macro_rules! field {
                ($id:ident, $value:expr) => {{
                    let start = std::mem::offset_of!(FILEDESCRIPTORW, $id);
                    record[start..start + 4].copy_from_slice(&($value as u32).to_le_bytes());
                }};
            }
            field!(dwFlags, FD_ATTRIBUTES.0 | FD_FILESIZE.0);
            if let Some(n) = size {
                field!(nFileSizeHigh, n >> 32);
                field!(nFileSizeLow, n);
            } else {
                field!(dwFileAttributes, 16);
            }
            let offset = std::mem::offset_of!(FILEDESCRIPTORW, cFileName);
            for (i, c) in name.encode_utf16().enumerate() {
                record[offset + i * 2..offset + i * 2 + 2].copy_from_slice(&c.to_le_bytes())
            }
            data.extend(record);
        }
        data
    }
    fn plain(data: &[u8]) -> io::Result<PasteData> {
        decode(data, || panic!("unexpected virtual file request")).map(|(_, data)| data)
    }
    #[test]
    fn bounded_frames_and_invalid_results() {
        assert!(read(&mut &u32::MAX.to_le_bytes()[..]).is_err());
        assert!(read(&mut &[4, 0, 0, 0, 1][..]).is_err());
        assert!(plain(&[2, 1, 0, 0, 0]).is_err());
        assert!(plain(&[8, 1, 0, 0, 0, 255]).is_err());
        assert!(plain(&[9, 1, 0, 0, 0]).is_err());
    }
    #[test]
    fn cut_keeps_sequence_and_unicode() {
        let paths = [std::path::PathBuf::from(r"C:\资料\a b.txt")];
        let mut data = vec![2, 7, 0, 0, 0];
        data.extend(clipboard::encode(&paths).unwrap());
        let PasteData::Files(files) = plain(&data).unwrap() else {
            panic!()
        };
        assert!(files.cut);
        assert_eq!(files.sequence, 7);
        assert_eq!(files.paths, paths);
    }
    #[test]
    fn remote_descriptor_is_only_copied_after_a_complete_stream() {
        let data = descriptor(&[
            (r"子目录\hello.txt", Some(3)),
            ("empty.txt", Some(0)),
            ("空目录", None),
        ]);
        let mut parts = [
            vec![BLOCK, 10],
            vec![BLOCK, 20, 30],
            vec![BLOCK],
            vec![BLOCK],
            vec![COMPLETE],
        ]
        .into_iter();
        let (seq, PasteData::Virtual(files)) = decode(&data, || Ok(parts.next().unwrap())).unwrap()
        else {
            panic!("virtual files expected");
        };
        assert_eq!(seq, 29);
        let items = files.manifest().unwrap();
        assert_eq!(items.len(), 4);
        assert!(items[0].entry.folder && items[3].entry.folder);
        assert_eq!(items[1].relative, r"子目录\hello.txt");
        for i in [1, 2, 1] {
            let mut bytes = Vec::new();
            files
                .stream(&items[i].entry, Default::default(), &mut bytes)
                .unwrap();
            assert_eq!(bytes, if i == 1 { vec![10, 20, 30] } else { vec![] });
        }
    }
    #[test]
    fn redirected_files_reject_interrupted_oversized_or_unsafe_payloads() {
        for (name, size) in [(r"..\file", 1), ("a:", 1), ("a", (1 << 30) + 1)] {
            assert!(plain(&descriptor(&[(name, Some(size))])).is_err());
        }
        let data = descriptor(&[("x", Some(2))]);
        for frames in [
            vec![vec![BLOCK, 1], vec![BLOCK]],
            vec![vec![BLOCK, 1, 2], vec![COMPLETE]],
            vec![vec![BLOCK, 1, 2, 3]],
            vec![vec![BLOCK, 1, 2], vec![BLOCK], vec![10, b'x']],
            vec![vec![BLOCK, 1, 2], vec![BLOCK], vec![BLOCK]],
            vec![vec![BLOCK, 1, 2], vec![BLOCK]],
        ] {
            let mut parts = frames.into_iter();
            assert!(decode(&data, || parts.next().ok_or(ErrorKind::Interrupted.into())).is_err());
        }
    }
    #[test]
    fn redirected_content_checks_generation_and_paths_only_do_not_request_bytes() {
        assert!(clipboard::check_sequence(0, 0).is_err());
        assert!(clipboard::check_sequence(13, 14).is_err());
        assert!(clipboard::check_sequence(14, 14).is_ok());
        assert!(matches!(
            plain(&[VIRTUAL_AVAILABLE, 14, 0, 0, 0]),
            Ok(PasteData::VirtualAvailable)
        ));
        let (seq, PasteData::Text(value)) =
            decode(&[8, 14, 0, 0, 0, b'h', b'i'], || unreachable!()).unwrap()
        else {
            panic!("text expected");
        };
        assert_eq!((seq, value.as_str()), (14, "hi"));
    }
}
