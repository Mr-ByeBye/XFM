use super::*;
use std::fs;
#[cfg(windows)]
use std::time::Instant;
#[cfg(target_os = "macos")]
use xfm_platform_macos::Mac as TestPlatform;
#[cfg(windows)]
use xfm_platform_windows::Windows as TestPlatform;

// 最小 7z 目录, 存储一个无压缩文件. 独立构造索引以免在正式依赖中启用写入或加密
fn seven_file() -> Vec<u8> {
    let data = b"hello";
    let mut header = vec![
        1, 4, 6, 0, 1, 9, 5, 0, 7, 11, 1, 0, 1, 1, 0, 12, 5, 0, 8, 10, 1,
    ];
    header.extend(crc32fast::hash(data).to_le_bytes());
    header.extend([0, 0, 5, 1, 17, 13, 0]);
    for unit in "图.txt\0".encode_utf16() {
        header.extend(unit.to_le_bytes());
    }
    header.extend([0, 0]);
    seven_archive(data, header)
}

fn seven_archive(data: &[u8], header: Vec<u8>) -> Vec<u8> {
    let mut start = (data.len() as u64).to_le_bytes().to_vec();
    start.extend((header.len() as u64).to_le_bytes());
    start.extend(crc32fast::hash(&header).to_le_bytes());
    let mut file = b"7z\xbc\xaf'\x1c\x00\x03".to_vec();
    file.extend(crc32fast::hash(&start).to_le_bytes());
    file.extend(start);
    file.extend(data);
    file.extend(header);
    file
}

#[test]
fn seven_export_uses_file_table_with_empty_entries_and_multiple_blocks() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("blocks.7z");
    // 两个独立的 Copy 块. 文件表的第 0 项是目录, 第 2 项是空文件.
    let mut header = vec![
        1, 4, 6, 0, 2, 9, 5, 5, 0, 7, 11, 2, 0, 1, 1, 0, 1, 1, 0, 12, 5, 5, 0, 8, 10, 1,
    ];
    for data in [b"first", b"other"] {
        header.extend(crc32fast::hash(data).to_le_bytes());
    }
    let names = "d\0d/a\0empty\0b\0".encode_utf16().collect::<Vec<_>>();
    header.extend([
        0,
        0,
        5,
        4,
        14,
        1,
        0xa0,
        15,
        1,
        0x40,
        17,
        (names.len() * 2 + 1) as u8,
        0,
    ]);
    for unit in names {
        header.extend(unit.to_le_bytes());
    }
    header.extend([0, 0]);
    fs::write(&path, seven_archive(b"firstother", header)).unwrap();
    for (id, name, expected) in [
        ("1", "a", b"first".as_slice()),
        ("2", "empty", b""),
        ("3", "b", b"other"),
    ] {
        let item = xfm_platform::PortableEntry {
            id: id.into(),
            name: name.into(),
            folder: false,
            bytes: Some(expected.len() as u64),
            available: true,
            modified: None,
            capacity: None,
            free: None,
        };
        let mut result = Vec::new();
        read_member(
            File::open(&path).unwrap(),
            "7z",
            &item,
            &Default::default(),
            &mut result,
        )
        .unwrap();
        assert_eq!(result, expected);
    }
}

fn rar_file(volume: bool) -> Vec<u8> {
    let mut file = b"Rar!\x1a\x07\x00".to_vec();
    let block = |out: &mut Vec<u8>, body: &[u8]| {
        out.extend((crc32fast::hash(body) as u16).to_le_bytes());
        out.extend(body);
    };
    block(
        &mut file,
        &[0x73, u8::from(volume), 0, 13, 0, 0, 0, 0, 0, 0, 0],
    );
    let data = b"hello";
    let mut header = vec![0x74, 0, 0x80, 37, 0, 5, 0, 0, 0, 5, 0, 0, 0, 2];
    header.extend(crc32fast::hash(data).to_le_bytes());
    header.extend([0, 0, 0, 0, 20, 0x30, 5, 0, 32, 0, 0, 0]);
    header.extend(b"a.txt");
    block(&mut file, &header);
    file.extend(data);
    block(&mut file, &[0x7b, 0, 0, 7, 0]);
    file
}

#[test]
fn indexes_are_read_only_and_corruption_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    for (ext, bytes, name) in [
        ("7z", seven_file(), "图.txt"),
        ("rar", rar_file(false), "a.txt"),
    ] {
        let path = dir.path().join(format!("样例 1.{ext}"));
        fs::write(&path, &bytes).unwrap();
        let index = read_index(&TestPlatform, &path, ext, || false).unwrap();
        assert_eq!(index.entries.len(), 1);
        assert_eq!(index.entries[0].name, name);
        assert_eq!(index.entries[0].size, 5);
        assert_eq!(index.entries[0].packed, Some(5));
        assert_eq!(index.packed_total, 5);
        #[cfg(windows)]
        {
            let mut result = Vec::new();
            let item = xfm_platform::PortableEntry {
                id: "0".into(),
                name: name.into(),
                folder: false,
                bytes: Some(5),
                available: true,
                modified: None,
                capacity: None,
                free: None,
            };
            read_member(
                File::open(&path).unwrap(),
                ext,
                &item,
                &Default::default(),
                &mut result,
            )
            .unwrap();
            assert_eq!(result, b"hello");
        }
        assert_eq!(fs::read(&path).unwrap(), bytes);
        fs::write(&path, &bytes[..16]).unwrap();
        assert_eq!(
            read_index(&TestPlatform, &path, ext, || false).unwrap_err(),
            Failure::Invalid
        );
    }
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
}

#[test]
fn checked_indexes_reject_replaced_archives_with_identical_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let ops = TestPlatform.file_ops().unwrap();
    for (ext, bytes) in [("7z", seven_file()), ("rar", rar_file(false))] {
        let path = dir.path().join(format!("样例.{ext}"));
        fs::write(&path, &bytes).unwrap();
        let expected = Some(ops.inspect(&path).unwrap().stamp.id);
        let read = || read_index_checked(&TestPlatform, &path, ext, expected, || false);
        assert_eq!(read().unwrap().entries.len(), 1);
        fs::rename(&path, dir.path().join(format!("原件.{ext}"))).unwrap();
        fs::write(&path, &bytes).unwrap();
        assert_eq!(read().unwrap_err(), Failure::Changed);
        assert_eq!(
            read_index(&TestPlatform, &path, ext, || false)
                .unwrap()
                .entries
                .len(),
            1
        );
    }
}

#[test]
fn refuses_volumes_and_stops_during_io() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("part1.rar");
    fs::write(&path, rar_file(true)).unwrap();
    assert_eq!(
        read_index(&TestPlatform, &path, "rar", || false).unwrap_err(),
        Failure::Volume
    );
    let calls = AtomicUsize::new(0);
    assert_eq!(
        read_index(&TestPlatform, &path, "rar", move || calls
            .fetch_add(1, Ordering::Relaxed)
            > 1)
        .unwrap_err(),
        Failure::Cancelled
    );
    let mut source = Source {
        file: File::open(path).unwrap(),
        cancel: Arc::new(|| false),
        bytes: Arc::new(AtomicUsize::new(READ_BYTES - 1)),
    };
    let mut buf = [0; 8];
    assert_eq!(source.read(&mut buf).unwrap(), 1);
    assert!(source.read(&mut buf).is_err());
}

#[cfg(windows)]
#[test]
#[ignore = "仅对 XFM_ARCHIVE_SAMPLE 指定的本地或 SMB 临时归档做 Release 测量"]
fn archive_read_probe() {
    use windows::Win32::System::{
        ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
        Threading::GetCurrentProcess,
    };
    let path = std::path::PathBuf::from(std::env::var_os("XFM_ARCHIVE_SAMPLE").unwrap());
    let ext = path
        .extension()
        .unwrap()
        .to_str()
        .unwrap()
        .to_ascii_lowercase();
    let mut times = Vec::new();
    let mut bytes = 0;
    let mut entries = 0;
    for i in 0..6 {
        let start = Instant::now();
        let (index, n) =
            measured_index(&TestPlatform, &path, &ext, None, Arc::new(|| false)).unwrap();
        if i > 0 {
            times.push(start.elapsed().as_micros());
        }
        entries = index.entries.len();
        bytes = n;
    }
    times.sort();
    let mut counters = PROCESS_MEMORY_COUNTERS::default();
    counters.cb = std::mem::size_of_val(&counters) as u32;
    // 测试进程伪句柄仅用于本次同步查询, 输出缓冲区的大小与类型一致
    unsafe {
        GetProcessMemoryInfo(
            GetCurrentProcess(),
            &mut counters,
            std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        )
        .unwrap();
    }
    println!(
        "archive={ext} entries={entries} bytes={bytes} median_us={} peak_working_set={}",
        times[2], counters.PeakWorkingSetSize
    );
}

#[cfg(windows)]
#[test]
fn selected_zip_crc_name_and_cancellation() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("demo.zip");
    let mut data = futures_lite::future::block_on(async {
        let mut zip = async_zip::base::write::ZipFileWriter::new(Vec::new());
        for name in ["子目录/a.txt", "../a.txt"] {
            zip.write_entry_whole(
                async_zip::ZipEntryBuilder::new(name.into(), async_zip::Compression::Stored),
                b"hello",
            )
            .await
            .unwrap();
        }
        zip.close().await.unwrap()
    });
    fs::write(&path, &data).unwrap();
    let read = |i: &str, c: bool| {
        let mut bytes = Vec::new();
        let item = xfm_platform::PortableEntry {
            id: i.into(),
            name: "a.txt".into(),
            folder: false,
            bytes: Some(5),
            available: true,
            modified: None,
            capacity: None,
            free: None,
        };
        read_member(
            File::open(&path).unwrap(),
            "zip",
            &item,
            &std::sync::atomic::AtomicBool::new(c),
            &mut bytes,
        )
        .map(|_| bytes)
    };
    assert_eq!(read("0", false).unwrap(), b"hello");
    assert!(read("1", false).is_err());
    assert!(read("0", true).is_err());
    let pos = data.windows(5).position(|b| b == b"hello").unwrap();
    data[pos] ^= 1;
    fs::write(&path, data).unwrap();
    assert!(read("0", false).is_err());
}
