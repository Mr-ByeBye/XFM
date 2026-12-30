//! 第三方扩展的 DLL 初始化可能持有整个进程的加载锁, 后台线程不足以保护窗口.
//! 普通浏览只在独立进程取系统图标和枚举 WPD. 不让传输,打开文件或用户命令进入这些作业.
use std::{
    ffi::{OsStr, OsString},
    io::{self, ErrorKind, Read, Write},
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::PathBuf,
};
use xfm_platform::{FileIcon, FileIconKind, PortableDevice, PreviewImage, ShellLabel};

pub(super) mod bin;
mod process;
pub(crate) use process::{Worker, job_for};
pub(crate) const PROBE: u8 = 9;
use process::{DEVICES, ICONS};
const FLAG: &str = "--xfm-private-shell-worker";
const MAX_FRAME: usize = 16 * 1024 * 1024;
const MAX_DEVICES: usize = 128;
const FOLDER: u8 = 1;
const TYPE: u8 = 2;
const SYSTEM: u8 = 3;
const THUMB: u8 = 4;
const BOTH: u8 = 5;
const TASKBAR: u8 = 6;
const PORTABLE: u8 = 7;
const CATALOG: u8 = 8;
// 设置采样只传一级菜单, 沿用菜单宿主的行数和回包上限
pub(super) const MAX_CATALOG_LABELS: usize = 512;
const MAX_CATALOG_BYTES: usize = 512 * 1024;

fn write_frame(out: &mut impl Write, data: &[u8]) -> io::Result<()> {
    if data.len() > MAX_FRAME {
        return Err(ErrorKind::InvalidData.into());
    }
    out.write_all(&(data.len() as u32).to_le_bytes())?;
    out.write_all(data)?;
    out.flush()
}
fn read_frame(input: &mut impl Read) -> io::Result<Vec<u8>> {
    let mut header = [0; 4];
    input.read_exact(&mut header)?;
    let len = u32::from_le_bytes(header) as usize;
    if len > MAX_FRAME {
        return Err(ErrorKind::InvalidData.into());
    }
    let mut data = vec![0; len];
    input.read_exact(&mut data)?;
    Ok(data)
}

fn request(kind: &FileIconKind) -> Option<Vec<u8>> {
    let (mut data, name): (_, &OsStr) = match kind {
        FileIconKind::Program(_) | FileIconKind::MenuExtension(_) | FileIconKind::MenuBranch(_) => {
            return None;
        }
        FileIconKind::Folder => return Some(vec![FOLDER]),
        FileIconKind::File(ext) => (vec![TYPE], ext.as_deref().unwrap_or_default()),
        FileIconKind::Preview {
            image,
            path,
            pixels,
            ..
        } => {
            let code = match image {
                PreviewImage::SystemIcon => SYSTEM,
                PreviewImage::ThumbnailOnly => THUMB,
                PreviewImage::ThumbnailOrSystemIcon => BOTH,
            };
            (vec![code, (*pixels).clamp(16, 192) as u8], path.as_os_str())
        }
    };
    for unit in name.encode_wide() {
        if data.len() >= 65534 || unit == 0 {
            return None;
        }
        data.extend(unit.to_le_bytes());
    }
    Some(data)
}
fn wide(data: &[u8]) -> Option<OsString> {
    if !data.len().is_multiple_of(2) || data.len() > 65534 {
        return None;
    }
    let units: Vec<_> = data
        .as_chunks::<2>()
        .0
        .iter()
        .map(|p| u16::from_le_bytes(*p))
        .collect();
    (!units.contains(&0)).then(|| OsString::from_wide(&units))
}

fn icon_kind(data: &[u8]) -> Option<FileIconKind> {
    match data {
        [FOLDER] => Some(FileIconKind::Folder),
        [TYPE, raw @ ..] => {
            let ext = wide(raw)?;
            if ext.to_string_lossy().contains(['\\', '/', ':']) {
                return None;
            }
            Some(FileIconKind::File((!ext.is_empty()).then_some(ext)))
        }
        [code @ (SYSTEM | THUMB | BOTH), pixels, raw @ ..] => {
            let path = PathBuf::from(wide(raw)?);
            if !path.is_absolute() {
                return None;
            }
            let image = match *code {
                SYSTEM => PreviewImage::SystemIcon,
                THUMB => PreviewImage::ThumbnailOnly,
                _ => PreviewImage::ThumbnailOrSystemIcon,
            };
            Some(FileIconKind::Preview {
                path,
                modified: None,
                bytes: None,
                pixels: u32::from(*pixels),
                image,
            })
        }
        _ => None,
    }
}

fn decode_icon(mut data: Vec<u8>) -> Option<FileIcon> {
    let size = u32::from_le_bytes(data.get(..4)?.try_into().ok()?);
    if !(1..=256).contains(&size) || data.len() != 4 + (size * size * 4) as usize {
        return None;
    }
    data.drain(..4);
    Some(FileIcon { size, bgra: data })
}

fn device_list(items: &[PortableDevice]) -> Option<Vec<u8>> {
    if items.len() > MAX_DEVICES {
        return None;
    }
    let mut out = vec![items.len() as u8];
    for item in items {
        for text in [&item.id, &item.name] {
            let len = u16::try_from(text.len()).ok()?;
            if out.len() + 2 + text.len() > MAX_FRAME {
                return None;
            }
            out.extend(len.to_le_bytes());
            out.extend(text.as_bytes());
        }
    }
    Some(out)
}
fn decode_devices(data: &[u8]) -> Option<Vec<PortableDevice>> {
    let (&n, mut rest) = data.split_first()?;
    if usize::from(n) > MAX_DEVICES {
        return None;
    }
    let mut items = Vec::new();
    let mut next = || {
        let (len, body) = rest.split_at_checked(2)?;
        let (s, tail) =
            body.split_at_checked(usize::from(u16::from_le_bytes(len.try_into().ok()?)))?;
        rest = tail;
        let value = std::str::from_utf8(s).ok()?;
        (!value.is_empty() && !value.contains('\0')).then(|| value.to_owned())
    };
    for _ in 0..n {
        items.push(PortableDevice {
            id: next()?,
            name: next()?,
        })
    }
    rest.is_empty().then_some(items)
}
const PROGRESS: u8 = 11;
pub(super) fn progress(hwnd: std::num::NonZeroIsize, value: xfm_platform::TaskProgress) {
    use xfm_platform::TaskProgress::*;
    let (state, n) = match value {
        Clear => (0, 0),
        Busy => (1, 0),
        Normal(n) => (2, n),
        Paused(n) => (3, n),
        Failed => (4, 100),
    };
    let mut data = vec![PROGRESS, state, n];
    data.extend(hwnd.get().to_le_bytes());
    if let Ok(reply) = process::PROGRESS.call(data)
        && reply != [1]
    {
        crate::diagnostics::failure("taskbar", ErrorKind::Other)
    }
}
fn set_progress(state: u8, n: u8, raw: &[u8]) -> Option<Vec<u8>> {
    use windows::Win32::{Foundation::HWND, System::Com::*, UI::Shell::*};
    let hwnd = HWND(isize::from_le_bytes(raw.try_into().ok()?) as *mut _);
    let flag = match state {
        0 => TBPF_NOPROGRESS,
        1 => TBPF_INDETERMINATE,
        2 => TBPF_NORMAL,
        3 => TBPF_PAUSED,
        4 => TBPF_ERROR,
        _ => return None,
    };
    // 任务栏 COM 只在专用工作进程 STA 上短暂持有
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().ok()?;
        let result = (|| {
            let bar: ITaskbarList3 =
                CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER).ok()?;
            bar.HrInit().ok()?;
            if state >= 2 {
                bar.SetProgressValue(hwnd, u64::from(n.clamp(1, 100)), 100)
                    .ok()?
            }
            bar.SetProgressState(hwnd, flag).ok()?;
            Some(vec![1])
        })();
        CoUninitialize();
        result
    }
}
pub(super) mod columns;
mod version;
const FIELDS: u8 = 13;
pub(crate) fn property_fields(path: &std::path::Path) -> Option<Vec<(&'static str, String)>> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    let names = match ext.as_str() {
        "lnk" => ["目标", "起始位置", "参数", ""],
        "exe" | "dll" => ["产品名称", "文件版本", "公司", "文件描述"],
        _ => return None,
    };
    let mut frame = vec![FIELDS];
    frame.extend(path.as_os_str().encode_wide().flat_map(u16::to_le_bytes));
    let fields: [String; 4] = serde_json::from_slice(&process::LINKS.call(frame).ok()?).ok()?;
    Some(
        names
            .into_iter()
            .zip(fields)
            .filter(|(k, v)| !k.is_empty() && !v.is_empty())
            .collect(),
    )
}
const LINK_TARGET: u8 = 10;
pub(crate) fn shortcut_target(path: &std::path::Path) -> Option<String> {
    let mut frame = vec![LINK_TARGET];
    frame.extend(path.as_os_str().encode_wide().flat_map(u16::to_le_bytes));
    String::from_utf8(process::LINKS.call(frame).ok()?).ok()
}
fn respond(data: &[u8]) -> Option<Vec<u8>> {
    match data {
        [super::cloud::DISCOVER] => super::cloud::registrations(),
        [super::cloud::VERIFY, raw @ ..] => {
            super::cloud::identity(std::path::Path::new(std::str::from_utf8(raw).ok()?))
        }
        [12] => bin::enumerate(),
        [PORTABLE] => device_list(&super::portable::devices().ok()?),
        [PROGRESS, state, n, raw @ ..] => set_progress(*state, *n, raw),
        [columns::COLUMNS, raw @ ..] => columns::respond(raw),
        [FIELDS, raw @ ..] => {
            let path = PathBuf::from(wide(raw)?);
            if !crate::preview::local(&path) {
                return None;
            }
            let fields = match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
                "lnk" => crate::icons::shortcut::fields(&path)?,
                "exe" | "dll" => version::read(&path)?,
                _ => return None,
            };
            serde_json::to_vec(&fields).ok()
        }
        [LINK_TARGET, raw @ ..] => {
            let path = PathBuf::from(wide(raw)?);
            if !path.extension()?.eq_ignore_ascii_case("lnk") || !crate::preview::local(&path) {
                return None;
            }
            Some(crate::icons::shortcut::target(&path)?.into_bytes())
        }
        [TASKBAR] => super::window::folder_pixels(),
        [PROBE, raw @ ..] => super::shell_menu::probe::handle(raw).ok(),
        [CATALOG, raw @ ..] => {
            let mut raw = raw;
            let (blocked, background, drive): (Vec<String>, bool, bool) =
                serde_json::from_slice(&read_frame(&mut raw).ok()?).ok()?;
            let paths = sample_paths(raw)?;
            let labels = super::shell_menu::labels(paths, &blocked, background, drive).ok()?;
            encode_labels(&labels)
        }
        _ => {
            let icon = super::icons::file_icon(&icon_kind(data)?)?;
            let mut out = icon.size.to_le_bytes().to_vec();
            out.extend(icon.bgra);
            Some(out)
        }
    }
}

fn encode_labels(labels: &[ShellLabel]) -> Option<Vec<u8>> {
    if labels.len() > MAX_CATALOG_LABELS
        || labels.iter().map(|l| l.name.len()).sum::<usize>() > MAX_CATALOG_BYTES
    {
        return None;
    }
    let bytes = serde_json::to_vec(labels).ok()?;
    (bytes.len() <= MAX_CATALOG_BYTES).then_some(bytes)
}

fn decode_labels(data: &[u8]) -> io::Result<Vec<ShellLabel>> {
    if data.len() > MAX_CATALOG_BYTES {
        return Err(ErrorKind::InvalidData.into());
    }
    let labels: Vec<ShellLabel> =
        serde_json::from_slice(data).map_err(|_| ErrorKind::InvalidData)?;
    if labels.len() > MAX_CATALOG_LABELS
        || labels
            .iter()
            .any(|l| l.name.is_empty() || l.name.contains('\0'))
    {
        return Err(ErrorKind::InvalidData.into());
    }
    Ok(labels)
}

fn sample_paths(mut data: &[u8]) -> Option<Vec<PathBuf>> {
    let mut paths = Vec::new();
    while !data.is_empty() {
        if paths.len() >= 64 {
            return None;
        }
        let path = PathBuf::from(wide(&read_frame(&mut data).ok()?)?);
        if !path.is_absolute() {
            return None;
        }
        paths.push(path);
    }
    Some(paths)
}

// 设置页采样也会触发 QueryContextMenu, 不能放在窗口进程的后台线程
pub(super) fn labels(
    samples: Vec<PathBuf>,
    blocked: Vec<String>,
    background: bool,
    drive: bool,
) -> io::Result<Vec<ShellLabel>> {
    let mut request = vec![CATALOG];
    if samples.is_empty() || samples.len() > 64 {
        return Err(ErrorKind::InvalidInput.into());
    }
    write_frame(
        &mut request,
        &serde_json::to_vec(&(blocked, background, drive))?,
    )?;
    for path in samples {
        let data: Vec<_> = path
            .as_os_str()
            .encode_wide()
            .flat_map(u16::to_le_bytes)
            .collect();
        if request.len() + 4 + data.len() > MAX_FRAME {
            return Err(ErrorKind::InvalidInput.into());
        }
        write_frame(&mut request, &data)?;
    }
    // 设置页每次手动采样拥有独立进程, 不能复用上一次过滤规则或图标进程.
    let data = Worker::start()?.exchange(
        request,
        std::time::Instant::now() + std::time::Duration::from_secs(5),
    )?;
    decode_labels(&data)
}

pub fn run_if_requested() -> bool {
    if std::env::args_os().nth(1).is_none_or(|arg| arg != FLAG) {
        return false;
    }
    crate::worker_ready();
    let mut input = io::stdin().lock();
    let mut output = io::BufWriter::new(io::stdout().lock());
    let mut diagnostic = false;
    while let Ok(frame) = read_frame(&mut input) {
        if frame.first() == Some(&PROBE) && !diagnostic {
            // 全部样本复用同一 STA 和进程级过滤器. 不在两次读取之间卸载 COM.
            if unsafe { windows::Win32::System::Ole::OleInitialize(None) }.is_err() {
                break;
            }
            diagnostic = true;
        }
        if diagnostic && frame.first() != Some(&PROBE) {
            break;
        }
        if write_frame(&mut output, &respond(&frame).unwrap_or_default()).is_err() {
            break;
        }
    }
    if diagnostic {
        // 同一工作线程上的最后一次查询已释放菜单对象.
        unsafe { windows::Win32::System::Ole::OleUninitialize() };
    }
    true
}

pub(super) fn icon(kind: &FileIconKind) -> Option<FileIcon> {
    decode_icon(ICONS.call(request(kind)?).ok()?)
}
pub(super) fn folder() -> Option<Vec<u8>> {
    ICONS.call(vec![TASKBAR]).ok()
}
pub(super) fn devices() -> io::Result<Vec<PortableDevice>> {
    if !super::portable::has_interfaces()? {
        return Ok(Vec::new());
    }
    let data = DEVICES.call(vec![PORTABLE])?;
    decode_devices(&data).ok_or_else(|| ErrorKind::NotConnected.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn menu_program_icon_never_starts_a_shell_job() {
        let kind = FileIconKind::Program(r"C:\test\app.exe".into());
        assert!(request(&kind).is_none());
        assert!(
            crate::icons::shortcut::program(std::path::Path::new(r"\\server\share\app.exe"))
                .is_none()
        );
    }
    #[test]
    fn menu_catalog_preserves_submenus_and_rejects_invalid_frames() {
        let labels = [false, true].map(|submenu| ShellLabel {
            name: "示例 \"ABC\"".into(),
            submenu,
        });
        let data = encode_labels(&labels).unwrap();
        assert_eq!(decode_labels(&data).unwrap(), labels);
        assert!(decode_labels(&data[..data.len() - 1]).is_err());
        assert!(decode_labels(b"").is_err());
        assert!(decode_labels(b"[]").unwrap().is_empty());
        assert!(decode_labels(br#"[{"name":"Example"}]"#).is_err());
        let many = vec![labels[0].clone(); MAX_CATALOG_LABELS + 1];
        assert!(encode_labels(&many).is_none());
        assert!(decode_labels(&serde_json::to_vec(&many).unwrap()).is_err());
        assert!(decode_labels(&vec![b' '; MAX_CATALOG_BYTES + 1]).is_err());
    }

    #[test]
    fn protocol_preserves_native_names_and_rejects_truncated_replies() {
        for kind in [
            FileIconKind::Folder,
            FileIconKind::File(Some("文档".into())),
            FileIconKind::Preview {
                path: PathBuf::from(r"C:\中文\test.png"),
                pixels: 48,
                bytes: None,
                modified: None,
                image: PreviewImage::ThumbnailOnly,
            },
        ] {
            assert_eq!(icon_kind(&request(&kind).unwrap()), Some(kind));
        }
        assert!(decode_icon(u32::MAX.to_le_bytes().to_vec()).is_none());
        assert!(decode_icon(vec![16, 0, 0, 0, 0]).is_none());
        assert!(read_frame(&mut &u32::MAX.to_le_bytes()[..]).is_err());
        assert!(icon_kind(&[TYPE, 0]).is_none());
        let list = vec![PortableDevice {
            id: "device".into(),
            name: "拯救者平板".into(),
        }];
        let bytes = device_list(&list).unwrap();
        assert_eq!(decode_devices(&bytes), Some(list));
        for n in 0..bytes.len() {
            assert!(decode_devices(&bytes[..n]).is_none())
        }
        assert_eq!(decode_devices(&[0]), Some(vec![]));
    }
}
