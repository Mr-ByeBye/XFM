//! Release 后台探针. 通过真实 Provider 到首份可用内容, 不创建窗口, 不含绘制
use super::{Output, Provider, document::Reader};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};
use xfm_core::{Entry, Kind};
use xfm_platform_windows::Windows;

fn root() -> PathBuf {
    let dir =
        PathBuf::from(std::env::var_os("XFM_PREVIEW_FIXTURE").expect("set XFM_PREVIEW_FIXTURE"));
    assert!(
        dir.is_absolute()
            && dir
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("xfm-preview-")
    );
    dir
}

#[test]
#[ignore = "仅为隔离的 Release 性能测试生成固定样本"]
fn fixtures() {
    use image::{Rgb, RgbImage};
    let dir = root();
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("short.txt"), "hello, 你好\n".repeat(256)).unwrap();
    fs::write(
        dir.join("large.txt"),
        "2026-12-16 INFO 目录预览成功 0123456789\n".repeat(45000),
    )
    .unwrap();
    fs::write(
        dir.join("crlf.log"),
        "2026-12-16 INFO directory ready 0123456789\r\n".repeat(42000),
    )
    .unwrap();
    fs::write(
        dir.join("code.rs"),
        "pub fn example() -> usize { let n = 123; n + 5 } // 示例\n".repeat(11500),
    )
    .unwrap();
    fs::write(
        dir.join("notes.md"),
        "# Test\n\n**hello** world [link](https://example.org) `abc`\n\n".repeat(1300),
    )
    .unwrap();
    fs::write(dir.join("icon.svg"),r##"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64"><rect fill="#245fa1" width="64" height="64" rx="6"/><circle fill="#d67212" fill-opacity=".6" cx="32" cy="32" r="25"/></svg>"##).unwrap();
    let make = |w, h| {
        RgbImage::from_fn(w, h, |x, y| {
            let hash = (x + y * w).wrapping_mul(2654435761);
            Rgb([
                (x / 4) as u8 ^ (hash >> 26) as u8,
                (y / 3) as u8 ^ (hash >> 27) as u8,
                (x + y) as u8,
            ])
        })
    };
    make(4096, 2730).save(dir.join("photo.jpg")).unwrap();
    make(1280, 800).save(dir.join("screen.png")).unwrap();
    let zip = futures_lite::future::block_on(async {
        let mut z = async_zip::base::write::ZipFileWriter::new(Vec::new());
        for i in 0..5000 {
            let name = format!("文件夹{}/item{i}.txt", i % 50);
            let entry =
                async_zip::ZipEntryBuilder::new(name.into(), async_zip::Compression::Stored);
            z.write_entry_whole(entry, b"test").await.unwrap();
        }
        z.close().await.unwrap()
    });
    fs::write(dir.join("many.zip"), zip).unwrap();
}

fn entry(path: &Path) -> Entry {
    let info = fs::metadata(path).unwrap();
    Entry {
        kind: Kind::File,
        path: path.to_owned(),
        name: path.file_name().unwrap().to_owned(),
        extension: path.extension().map(ToOwned::to_owned),
        size: Some(info.len()),
        modified: info.modified().ok(),
        symlink: false,
        hidden: false,
        details: Default::default(),
    }
}

fn memory() -> (usize, usize, usize) {
    use windows::Win32::System::{
        ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX},
        Threading::GetCurrentProcess,
    };
    let mut info = PROCESS_MEMORY_COUNTERS_EX::default();
    let bytes = std::mem::size_of_val(&info) as u32;
    info.cb = bytes;
    // 当前进程的伪句柄, EX 兼容基础结构, 按实际大小填充栈上缓冲
    unsafe {
        GetProcessMemoryInfo(
            GetCurrentProcess(),
            std::ptr::from_mut(&mut info).cast(),
            bytes,
        )
        .unwrap();
    }
    (
        info.PrivateUsage,
        info.PeakPagefileUsage,
        info.PeakWorkingSetSize,
    )
}

#[test]
#[ignore = "单进程单样本, 使用隔离的 Release 预览探针"]
fn request_timing() {
    let name = std::env::var("XFM_PREVIEW_CASE").unwrap();
    assert!(matches!(
        name.as_str(),
        "short.txt"
            | "large.txt"
            | "crlf.log"
            | "code.rs"
            | "notes.md"
            | "photo.jpg"
            | "screen.png"
            | "icon.svg"
            | "many.zip"
    ));
    let dir = root();
    let sample = entry(&dir.join(&name));
    let other = entry(&dir.join(if name == "short.txt" {
        "large.txt"
    } else {
        "short.txt"
    }));
    let idle = memory().0;
    let provider = Provider::start(Arc::new(Windows), super::render).unwrap();
    let mut signature = None;
    let mut held = 0;
    for i in 0..12 {
        if i > 0 {
            let rx = provider.request(other.clone(), 1536, None, false);
            assert!(matches!(
                rx.recv_blocking(),
                Ok(Output::Document(_) | Output::Text(..))
            ));
        }
        let start = Instant::now();
        let rx = provider.request(sample.clone(), 1536, None, false);
        let output = rx.recv_blocking().unwrap();
        let reader;
        let bytes = match &output {
            Output::Frame { image, .. } => image.as_bytes(0).unwrap(),
            Output::Archive(a) => a.listing.as_bytes(),
            Output::Info(_, reason) => panic!("{name}: {reason}"),
            Output::Text(slice, _) => slice.doc.text(false).body.as_bytes(),
            Output::Document(_) => {
                let Output::Document(doc) = output else {
                    unreachable!()
                };
                reader = Reader::new(doc);
                reader.probe_body().as_bytes()
            }
            _ => panic!("unexpected output"),
        };
        let us = start.elapsed().as_micros();
        if i == 0 {
            held = memory().0;
        }
        assert!(!bytes.is_empty());
        let hash = Sha256::digest(bytes);
        assert_eq!(*signature.get_or_insert(hash), hash);
        println!("TIMING {name} {i} {us}");
    }
    drop(provider);
    std::thread::sleep(Duration::from_millis(100));
    let (after, commit, ws) = memory();
    println!(
        "MEMORY {name} {idle} {held} {after} {commit} {ws} {:02x?}",
        signature.unwrap().as_slice()
    );
}
