//! 交互式窗口和剪贴板使用独立的一次性进程, 不占用图标服务, 不重放请求
use crate::{clipboard, shell_worker::Worker};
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
pub(crate) fn paste(content: bool, device: bool, cancel: &AtomicBool) -> io::Result<PasteData> {
    static BUSY: AtomicBool = AtomicBool::new(false);
    exclusive(&BUSY, || {
        let deadline = Instant::now() + Duration::from_secs(8);
        let response = Worker::start_for(PASTE)
            .and_then(|p| p.probe(vec![content as u8, device as u8], deadline, cancel))
            .inspect_err(|e| {
                if e.kind() != ErrorKind::Interrupted {
                    crate::diagnostics::failure("paste", e.kind())
                }
            })?;
        decode(&response)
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
    match paste(true, false, &AtomicBool::new(false)).ok()? {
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
fn decode(data: &[u8]) -> io::Result<PasteData> {
    Ok(match data {
        [0] => PasteData::Empty,
        [cut @ (1 | 2), a, b, c, d, raw @ ..] => PasteData::Files(ClipboardFiles {
            paths: clipboard::decode(raw)?,
            cut: *cut == 2,
            sequence: u32::from_le_bytes([*a, *b, *c, *d]),
        }),
        [tag @ 3..=7, bytes @ ..] => PasteData::Image(
            bytes.to_vec(),
            ["png", "gif", "jpg", "svg", "bmp"][usize::from(*tag - 3)],
        ),
        [8, raw @ ..] => {
            PasteData::Text(String::from_utf8(raw.to_vec()).map_err(|_| ErrorKind::InvalidData)?)
        }
        [9, raw @ ..] => {
            let selection = serde_json::from_slice(raw)?;
            PasteData::Device(Box::new(move || Ok(selection)))
        }
        [10, raw @ ..] => return Err(io::Error::other(String::from_utf8_lossy(raw).into_owned())),
        _ => return Err(ErrorKind::InvalidData.into()),
    })
}
fn snapshot(data: &[u8]) -> io::Result<Vec<u8>> {
    let [content, device] = data else {
        return Err(ErrorKind::InvalidInput.into());
    };
    match clipboard::get() {
        Ok(files) => {
            let mut out = vec![if files.cut { 2 } else { 1 }];
            out.extend(files.sequence.to_le_bytes());
            out.extend(clipboard::encode(&files.paths)?);
            return Ok(out);
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    if *device != 0
        && let Some(resolve) = crate::receive::clipboard()?
    {
        let mut out = vec![9];
        serde_json::to_writer(&mut out, &resolve()?)?;
        return Ok(out);
    }
    if *content != 0 {
        clipboard::content()
    } else {
        Ok(vec![0])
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
    #[test]
    fn bounded_frames_and_invalid_results() {
        assert!(read(&mut &u32::MAX.to_le_bytes()[..]).is_err());
        assert!(read(&mut &[4, 0, 0, 0, 1][..]).is_err());
        assert!(decode(&[2, 1, 0, 0, 0]).is_err());
        assert!(decode(&[8, 255]).is_err());
        assert!(decode(&[9]).is_err());
    }
    #[test]
    fn cut_keeps_sequence_and_unicode() {
        let paths = [std::path::PathBuf::from(r"C:\资料\a b.txt")];
        let mut data = vec![2, 7, 0, 0, 0];
        data.extend(clipboard::encode(&paths).unwrap());
        let PasteData::Files(files) = decode(&data).unwrap() else {
            panic!()
        };
        assert!(files.cut);
        assert_eq!(files.sequence, 7);
        assert_eq!(files.paths, paths);
    }
}
