use super::*;
use std::{
    io::Read,
    os::windows::ffi::OsStringExt,
    path::{Component, Path, PathBuf, Prefix},
};
use windows::{
    Win32::{
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistStream},
        UI::Shell::{ExtractIconExW, IShellLinkW, SHCreateMemStream, SLGP_RAWPATH, ShellLink},
    },
    core::Interface,
};

// 后台线程已初始化 COM 并确认快捷方式本身在本地. 只读内存流, 不 Resolve 或执行目标
fn read(path: &Path) -> Option<IShellLinkW> {
    const LIMIT: u64 = 1024 * 1024;
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > LIMIT as usize {
        return None;
    }
    // 内存流和接口均在调用线程释放, UTF-16 输出使用绑定提供的切片长度
    unsafe {
        let stream = SHCreateMemStream(Some(&bytes))?;
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        link.cast::<IPersistStream>().ok()?.Load(&stream).ok()?;
        Some(link)
    }
}
pub(crate) fn target(path: &Path) -> Option<String> {
    fields(path).map(|[target, ..]| target)
}
pub(crate) fn fields(path: &Path) -> Option<[String; 4]> {
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
    // 私有子进程 STA 只读链接本身, 不解析或访问链接指向的位置
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().ok()?;
        let result = read(path).and_then(|link| {
            let mut name = vec![0u16; 32768];
            link.GetPath(&mut name, ptr::null_mut(), SLGP_RAWPATH.0 as u32)
                .ok()?;
            let text = |s: &[u16]| {
                String::from_utf16_lossy(&s[..s.iter().position(|&c| c == 0).unwrap_or(s.len())])
            };
            let target = text(&name);
            name.fill(0);
            let dir = link
                .GetWorkingDirectory(&mut name)
                .map(|_| text(&name))
                .unwrap_or_default();
            name.fill(0);
            let args = link
                .GetArguments(&mut name)
                .map(|_| text(&name))
                .unwrap_or_default();
            Some([target, dir, args, String::new()])
        });
        CoUninitialize();
        result
    }
}
pub(super) fn load(path: &Path, size: u32) -> Option<FileIcon> {
    let link = read(path)?;
    // 同一 COM 单元内读取图标资源路径
    unsafe {
        let mut name = vec![0u16; 32768];
        let mut index = 0;
        if link.GetIconLocation(&mut name, &mut index).is_ok()
            && let Some(icon) = extract(&name, Some(index), size)
        {
            return Some(icon);
        }
        name.fill(0);
        link.GetPath(&mut name, ptr::null_mut(), SLGP_RAWPATH.0 as u32)
            .ok()?;
        extract(&name, None, size)
    }
}

// GPUI 的后台工作线程已使用 MTA, 每批链接在一个独立 STA 中顺序创建
pub(crate) fn batch(paths: &[PathBuf], parent: &Path) -> std::io::Result<()> {
    use std::io;
    static SLOT: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _permit = SLOT.try_lock().map_err(|_| io::ErrorKind::ResourceBusy)?;
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name("xfm-shortcuts".into())
            .spawn_scoped(scope, || {
                for path in paths {
                    create(path, parent).map_err(|e| {
                        io::Error::new(e.kind(), format!("{}: {e}", path.display()))
                    })?;
                }
                Ok(())
            })?
            .join()
            .map_err(|_| io::ErrorKind::Other)?
    })
}
fn create(path: &Path, parent: &Path) -> std::io::Result<()> {
    use std::io;
    use windows::{
        Win32::System::Com::{
            COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize, IPersistFile,
        },
        core::HSTRING,
    };
    if !path.is_absolute() || !parent.is_absolute() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut name = path
        .file_name()
        .ok_or(io::ErrorKind::InvalidInput)?
        .to_owned();
    name.push(".lnk");
    let tmp = tempfile::Builder::new()
        .suffix(".lnk")
        .tempfile_in(parent)?
        .into_temp_path();
    // 后台 STA 同步保存到独立临时文件, 释放所有 COM 接口后才提交, 同名文件保留
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let result = (|| -> windows::core::Result<()> {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            link.SetPath(&HSTRING::from(path.as_os_str()))?;
            link.cast::<IPersistFile>()?
                .Save(&HSTRING::from(tmp.as_os_str()), true)
        })();
        CoUninitialize();
        result?;
    }
    tmp.persist_noclobber(parent.join(name))
        .map_err(|e| e.error)
}
#[test]
fn shortcut_round_trip_no_overwrite() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("文件 a.txt");
    std::fs::write(&p, b"test").unwrap();
    // 模拟 GPUI 线程池的 COM 模式
    unsafe {
        use windows::Win32::System::Com::*;
        CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap();
        let result = batch(std::slice::from_ref(&p), d.path());
        CoUninitialize();
        result.unwrap();
    }
    let link = d.path().join("文件 a.txt.lnk");
    assert_eq!(target(&link).unwrap(), p.to_string_lossy());
    let before = std::fs::read(&link).unwrap();
    assert!(create(&p, d.path()).is_err());
    assert_eq!(before, std::fs::read(&link).unwrap());
}

// 菜单程序只读本机 EXE 的首个图标资源, 不查关联或调用第三方 Shell 扩展
pub(crate) fn program(path: &Path) -> Option<FileIcon> {
    if !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    {
        return None;
    }
    let name: Vec<_> = path
        .as_os_str()
        .encode_wide()
        .map(|c| if c == 47 { 92 } else { c })
        .chain([0])
        .collect();
    extract(&name, Some(0), 32)
}

fn extract(name: &[u16], index: Option<i32>, size: u32) -> Option<FileIcon> {
    let path = PathBuf::from(OsString::from_wide(
        &name[..name.iter().position(|&c| c == 0)?],
    ));
    let mut parts = path.components();
    if !matches!(parts.next(),Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::Disk(_)))
        || parts.next() != Some(Component::RootDir)
        || parts.any(|p| !matches!(p,Component::Normal(n) if !n.encode_wide().any(|c| c == 58)))
        || super::super::preview::summary_access(&path) != PreviewAccess::Local
    {
        return None;
    }
    let resource = path.extension().is_some_and(|ext| {
        ["exe", "ico", "dll", "icl", "cpl"]
            .iter()
            .any(|s| ext.eq_ignore_ascii_case(std::ffi::OsStr::new(s)))
    });
    let directory = path.is_dir();
    if directory || !resource {
        // 自定义图标无效则继续尝试目标. 普通文档只查类型, 不递归解析链接
        if index.is_some() {
            return None;
        }
        let kind = if directory {
            FileIconKind::Folder
        } else {
            FileIconKind::File(path.extension().map(|ext| ext.to_owned()))
        };
        return file_icon(&kind);
    }
    let mut icon = HICON::default();
    // 只提取本地文件资源, 不加载为可执行模块. 返回的 HICON 在本线程释放
    unsafe {
        ExtractIconExW(
            PCWSTR(name.as_ptr()),
            index.unwrap_or(0),
            Some(&mut icon),
            None,
            1,
        );
        if icon.is_invalid() {
            return None;
        }
        let side = if size <= 16 { 16 } else { 32 };
        let pixels = icon_pixels(icon, side);
        let _ = DestroyIcon(icon);
        pixels.map(|bgra| FileIcon {
            size: side as u32,
            bgra,
        })
    }
}
