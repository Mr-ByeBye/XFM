use super::*;
use std::{
    io::{self, Write},
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
};
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use xfm_platform::PortableEntry;
struct Example(AtomicUsize);
fn item(name: &str, n: Option<u64>) -> ExportItem {
    ExportItem {
        relative: name.into(),
        entry: PortableEntry {
            id: name.into(),
            name: name.into(),
            available: true,
            folder: n.is_none(),
            bytes: n,
            modified: None,
            capacity: None,
            free: None,
        },
    }
}
const LARGE: u64 = (1u64 << 32) + 17;
impl ExportFiles for Example {
    fn manifest(&self) -> io::Result<Vec<ExportItem>> {
        Ok(vec![
            item("目录", None),
            item("目录\\空目录", None),
            item("目录\\文件.bin", Some(2_000_003)),
            item("大文件", Some(LARGE)),
            item("截断", Some(2)),
            item("末尾失败", Some(1)),
        ])
    }
    fn stream(
        &self,
        entry: &PortableEntry,
        _: Arc<AtomicBool>,
        out: &mut (dyn Write + Send),
    ) -> io::Result<()> {
        self.0.fetch_add(1, Ordering::Relaxed);
        if entry.name == "截断" || entry.name == "末尾失败" {
            out.write_all(&[0])?;
            if entry.name == "末尾失败" {
                return Err(io::ErrorKind::NotConnected.into());
            }
            return Ok(());
        }
        let block = vec![37u8; 1024 * 1024];
        let mut left = entry.bytes.unwrap();
        while left > 0 {
            let n = left.min(block.len() as u64);
            out.write_all(&block[..n as usize])?;
            left -= n;
        }
        Ok(())
    }
}
fn stream(obj: &IDataObject, index: i32) -> Result<IStream> {
    let mut f = formats()[1];
    f.lindex = index;
    unsafe {
        let mut m = obj.GetData(&f)?;
        let s = m.u.pstm.as_ref().unwrap().clone();
        ReleaseStgMedium(&mut m);
        Ok(s)
    }
}

#[test]
fn receive_virtual_tree_without_retaining_the_sender() -> Result<()> {
    struct Attachments(&'static str, u64);
    impl ExportFiles for Attachments {
        fn manifest(&self) -> io::Result<Vec<ExportItem>> {
            Ok(vec![item(self.0, Some(self.1)), item("empty.bin", Some(0))])
        }
        fn stream(
            &self,
            e: &PortableEntry,
            _: Arc<AtomicBool>,
            out: &mut (dyn Write + Send),
        ) -> io::Result<()> {
            if e.name != "empty.bin" {
                out.write_all(b"test")?;
            }
            Ok(())
        }
    }
    // 在独立测试 STA 中构造真实 FILEGROUPDESCRIPTORW 和 IStream
    unsafe {
        OleInitialize(None)?;
    }
    let result = {
        let read = |name, size| {
            let object = proxy(Arc::new(Attachments(name, size))).unwrap();
            crate::receive::attachment::capture(&object, &Default::default())
        };
        for bad in [
            r"..\file",
            r"C:\bad",
            r"a\\b",
            "bad:stream",
            "empty.bin",
            "CON.txt",
            r"test\Lpt1.txt",
        ] {
            assert!(matches!(
                read(bad, 4),
                Err(xfm_platform::DropFailure::Invalid)
            ));
        }
        assert!(matches!(
            read("truncated", 5),
            Err(xfm_platform::DropFailure::Invalid)
        ));
        assert!(matches!(
            read("too-large", LARGE),
            Err(xfm_platform::DropFailure::Limit)
        ));
        let dual = proxy(Arc::new(Attachments("mail.txt", 4))).unwrap();
        assert!(matches!(
            crate::receive::read_drop(&dual, xfm_platform::DropKind::Device, &Default::default()),
            Ok(xfm_platform::DropFiles::Virtual(_))
        ));
        let Ok(xfm_platform::DropFiles::Virtual(snapshot)) = read(r"目录\文档.txt", 4) else {
            panic!("missing attachment")
        };
        let items = snapshot.manifest().unwrap();
        assert_eq!(items.len(), 3);
        assert!(items[0].entry.folder);
        assert_eq!(items[1].entry.name, "文档.txt");
        assert_eq!(items[2].entry.bytes, Some(0));
        for _ in 0..2 {
            let mut bytes = Vec::new();
            snapshot
                .stream(&items[1].entry, Default::default(), &mut bytes)
                .unwrap();
            assert_eq!(bytes, b"test");
        }
        Ok(())
    };
    unsafe {
        OleUninitialize();
    }
    result
}
#[test]
fn shell_proxy_lazily_reads_multi_selection_and_rejects_short_or_changed_content() -> Result<()> {
    unsafe {
        OleInitialize(None)?;
    }
    let result = check();
    unsafe { OleUninitialize() }
    result
}
fn check() -> Result<()> {
    let source = Arc::new(Example(AtomicUsize::new(0)));
    let obj = proxy(source.clone())?;
    unsafe {
        let mut m = obj.GetData(&formats()[0])?;
        let h = m.u.hGlobal;
        assert!(GlobalSize(h) >= 4 + 6 * size_of::<FILEDESCRIPTORW>());
        let p = GlobalLock(h).cast::<u8>();
        assert!(!p.is_null());
        assert_eq!(p.cast::<u32>().read_unaligned(), 6);
        let big = p.add(4).cast::<FILEDESCRIPTORW>().add(3).read_unaligned();
        assert_eq!((big.nFileSizeHigh, big.nFileSizeLow), (1, 17));
        let _ = GlobalUnlock(h);
        ReleaseStgMedium(&mut m);
        assert!(stream(&obj, 0).is_err());
        assert!(stream(&obj, 6).is_err());
        let file = stream(&obj, 2)?;
        assert_eq!(source.0.load(Ordering::Relaxed), 0);
        let mut buf = vec![0u8; 65537];
        let mut count = 0;
        loop {
            let mut n = 0;
            file.Read(buf.as_mut_ptr().cast(), buf.len() as u32, Some(&mut n))
                .ok()?;
            if n == 0 {
                break;
            }
            assert!(buf[..n as usize].iter().all(|b| *b == 37));
            count += n
        }
        assert_eq!(count, 2_000_003);
        let mut pos = 0;
        let mut n = 0;
        let big = stream(&obj, 3)?;
        big.Seek(-17, STREAM_SEEK_END, Some(&mut pos))?;
        assert_eq!(pos, 1 << 32);
        big.Read(buf.as_mut_ptr().cast(), 17, Some(&mut n)).ok()?;
        assert_eq!(n, 17);
        for i in [4, 5] {
            let bad = stream(&obj, i)?;
            assert!(bad.Read(buf.as_mut_ptr().cast(), 3, Some(&mut n)).is_err());
        }
    }
    Ok(())
}
#[test]
fn full_large_stream_has_bounded_reads_and_no_truncation() {
    let source = Arc::new(Example(AtomicUsize::new(0)));
    let stream = reader::open(source, item("大文件", Some(LARGE)).entry);
    let mut buf = vec![0u8; 1024 * 1024];
    let mut total = 0u64;
    loop {
        let mut n = 0;
        unsafe {
            stream
                .Read(buf.as_mut_ptr().cast(), buf.len() as u32, Some(&mut n))
                .ok()
                .unwrap()
        }
        if n == 0 {
            break;
        }
        assert_eq!(buf[0], 37);
        assert_eq!(buf[n as usize - 1], 37);
        total += n as u64;
    }
    assert_eq!(total, LARGE)
}

fn drop_into_shell_folder(
    dir: &std::path::Path,
    data: impl FnOnce() -> Result<IDataObject>,
    expected: DROPEFFECT,
) -> Result<()> {
    use windows::{
        Win32::System::SystemServices::{MK_CONTROL, MK_LBUTTON, MK_SHIFT, MODIFIERKEYS_FLAGS},
        core::HSTRING,
    };
    // 测试只向临时目录的原生 Shell 接收器提交复制或创建快捷方式, COM 接口在本 STA 反初始化前释放
    unsafe {
        OleInitialize(None)?;
    }
    let result: Result<()> = (|| unsafe {
        let folder: IShellItem =
            SHCreateItemFromParsingName(&HSTRING::from(dir.as_os_str()), None::<&IBindCtx>)?;
        let target: IDropTarget = folder.BindToHandler(None::<&IBindCtx>, &BHID_SFUIObject)?;
        let data = data()?;
        let (allowed, keys) = if expected == DROPEFFECT_LINK {
            (DROPEFFECT_COPY | DROPEFFECT_LINK, MK_CONTROL | MK_SHIFT)
        } else {
            (DROPEFFECT_COPY, MODIFIERKEYS_FLAGS(0))
        };
        let mut effect = allowed;
        target.DragEnter(&data, MK_LBUTTON | keys, POINTL::default(), &mut effect)?;
        assert_eq!(effect, expected);
        effect = allowed;
        target.Drop(&data, keys, POINTL::default(), &mut effect)?;
        assert_eq!(effect, expected);
        Ok(())
    })();
    unsafe { OleUninitialize() }
    result
}

#[test]
#[ignore = "Windows desktop Shell target, run manually in an isolated temp directory"]
fn native_shell_folder_copies_paths_and_leaves_sources_intact() -> Result<()> {
    let source = tempfile::tempdir().unwrap();
    let destination = tempfile::tempdir().unwrap();
    let names = ["文件 one.txt", "second.bin"];
    let paths = names.map(|name| source.path().join(name));
    for path in &paths {
        std::fs::write(path, b"drag sample").unwrap();
    }
    drop_into_shell_folder(destination.path(), || path_data(&paths), DROPEFFECT_COPY)?;
    for name in names {
        for folder in [source.path(), destination.path()] {
            assert_eq!(std::fs::read(folder.join(name)).unwrap(), b"drag sample");
        }
    }
    Ok(())
}

#[test]
#[ignore = "Windows desktop Shell target, run manually in an isolated temp directory"]
fn native_shell_folder_accepts_the_virtual_tree() -> Result<()> {
    struct Selection;
    impl ExportFiles for Selection {
        fn manifest(&self) -> io::Result<Vec<ExportItem>> {
            Ok(vec![
                item("目录", None),
                item("目录\\空目录", None),
                item("目录\\文件.bin", Some(2_000_003)),
                item("照片.jpg", Some(19)),
            ])
        }
        fn stream(
            &self,
            e: &PortableEntry,
            c: Arc<AtomicBool>,
            sink: &mut (dyn Write + Send),
        ) -> io::Result<()> {
            Example(AtomicUsize::new(0)).stream(e, c, sink)
        }
    }
    let temp = tempfile::tempdir().unwrap();
    drop_into_shell_folder(temp.path(), || proxy(Arc::new(Selection)), DROPEFFECT_COPY)?;
    assert!(temp.path().join("目录/空目录").is_dir());
    assert_eq!(
        std::fs::read(temp.path().join("目录/文件.bin")).unwrap(),
        vec![37u8; 2_000_003]
    );
    assert_eq!(
        std::fs::read(temp.path().join("照片.jpg")).unwrap(),
        [37u8; 19]
    );
    Ok(())
}

#[test]
#[ignore = "Windows desktop Shell target, run manually in an isolated temp directory"]
fn native_shell_folder_can_link_a_file_and_a_directory() -> Result<()> {
    let source = tempfile::tempdir().unwrap();
    let target = tempfile::tempdir().unwrap();
    let paths = [
        source.path().join("sample.txt"),
        source.path().join("folder"),
    ];
    std::fs::write(&paths[0], b"drag sample").unwrap();
    std::fs::create_dir(&paths[1]).unwrap();
    drop_into_shell_folder(target.path(), || path_data(&paths), DROPEFFECT_LINK)?;
    let links = std::fs::read_dir(target.path())
        .unwrap()
        .map(|item| item.unwrap().path())
        .collect::<Vec<_>>();
    assert_eq!(links.len(), 2);
    assert!(links.iter().all(|p| {
        p.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
    }));
    assert_eq!(std::fs::read(&paths[0]).unwrap(), b"drag sample");
    assert!(paths[1].is_dir());
    Ok(())
}
