use std::{cell::Cell, fs, io::ErrorKind};
use xfm_filesystem::preview::read_preview;
#[cfg(target_os = "macos")]
use xfm_platform_macos::Mac as TestPlatform;
#[cfg(windows)]
use xfm_platform_windows::Windows as TestPlatform;

#[cfg(windows)]
mod summary {
    use super::*;
    use std::path::Path;
    use xfm_core::{Entry, Kind};
    use xfm_filesystem::preview::{Summary, summary};
    use xfm_platform::FileId;

    fn entry(path: &Path, kind: Kind) -> Entry {
        Entry {
            path: path.to_owned(),
            name: path.file_name().unwrap().to_owned(),
            extension: path.extension().map(ToOwned::to_owned),
            kind,
            symlink: false,
            hidden: false,
            size: None,
            modified: None,
            details: Default::default(),
        }
    }

    #[test]
    fn folder_is_shallow_bounded_sorted_and_cancellable() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let folder = entry(root, Kind::Directory);
        let read = || summary(&TestPlatform, &folder, None, false, || false).unwrap();
        assert!(matches!(read(), Summary::Folder {items, more: false, ..} if items.is_empty()));
        fs::create_dir(root.join("子目录")).unwrap();
        fs::write(root.join("子目录").join("内部"), b"deep").unwrap();
        fs::write(root.join("item10"), b"ten").unwrap();
        fs::write(root.join("item2"), b"two").unwrap();
        let Summary::Folder { items, more, .. } = read() else {
            panic!("missing summary")
        };
        assert!(!more);
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].kind, Kind::Directory);
        assert_eq!(items[1].name, "item2");
        assert_eq!(items[2].size, Some(3));
        for index in 0..40 {
            fs::write(root.join(format!("more-{index}")), []).unwrap();
        }
        assert!(matches!(read(), Summary::Folder {items, more: true, ..} if items.len() == 32));
        let checks = Cell::new(0);
        let result = summary(&TestPlatform, &folder, None, true, || {
            checks.set(checks.get() + 1);
            checks.get() > 4
        });
        assert!(matches!(result, Err(e) if e.kind() == ErrorKind::Interrupted));
    }

    #[test]
    fn expansion_checks_ancestors_and_stops_at_one_level() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::create_dir_all(root.join("child/grandchild")).unwrap();
        let Summary::Folder { id, items, .. } = summary(
            &TestPlatform,
            &entry(root, Kind::Directory),
            None,
            false,
            || false,
        )
        .unwrap() else {
            panic!()
        };
        let read = |id| {
            xfm_filesystem::preview::child_summary(
                &TestPlatform,
                &[(root.to_owned(), id)],
                &items[0],
                false,
                || false,
            )
            .unwrap()
        };
        assert!(
            matches!(read(id),Summary::Folder{items,..} if items.len()==1 && items[0].name=="grandchild")
        );
        assert!(matches!(read(FileId(id.0, !id.1)), Summary::Status(_)));
        fs::rename(root.join("child"), root.join("old")).unwrap();
        fs::create_dir(root.join("child")).unwrap();
        assert!(matches!(read(id),Summary::Folder{items,..} if items.is_empty()));
    }

    #[test]
    fn folder_respects_the_originating_tab_hidden_setting() {
        use std::os::windows::fs::OpenOptionsExt;
        let temp = tempfile::tempdir().unwrap();
        let folder = entry(temp.path(), Kind::Directory);
        fs::File::options()
            .write(true)
            .create_new(true)
            .attributes(0x2) // FILE_ATTRIBUTE_HIDDEN
            .open(temp.path().join("hidden"))
            .unwrap();
        let read = |show| summary(&TestPlatform, &folder, None, show, || false).unwrap();
        assert!(
            matches!(read(false), Summary::Folder { items, hidden: true, .. } if items.is_empty())
        );
        assert!(
            matches!(read(true), Summary::Folder { items, hidden: false, .. } if items.len() == 1 && items[0].hidden)
        );
    }

    #[test]
    fn executable_uses_only_bounded_header_fields_and_checks_source_id() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("程序.EXE");
        let file = entry(&path, Kind::File);
        let read = |id| summary(&TestPlatform, &file, id, false, || false).unwrap();
        // 构造少量字段, 不使用真实程序
        let mut bytes = [0u8; 90];
        bytes[..2].copy_from_slice(b"MZ");
        bytes[60] = 64;
        bytes[64..68].copy_from_slice(b"PE\0\0");
        bytes[68..70].copy_from_slice(&0x8664u16.to_le_bytes());
        bytes[84] = 2;
        bytes[88..].copy_from_slice(&0x20bu16.to_le_bytes());
        fs::write(&path, bytes).unwrap();
        assert!(matches!(
            read(None),
            Summary::Executable {
                architecture: Some("x64"),
                bytes: 90
            }
        ));
        assert!(matches!(read(Some(FileId(0, 0))), Summary::Status(_)));
        assert_eq!(fs::read(&path).unwrap(), bytes);
        let mut distant = bytes[..64].to_vec();
        distant[60..64].copy_from_slice(&65537u32.to_le_bytes());
        distant.resize(65537, 0);
        distant.extend_from_slice(&bytes[64..]);
        fs::write(&path, distant).unwrap();
        assert!(matches!(
            read(None),
            Summary::Executable {
                architecture: None,
                ..
            }
        ));
        bytes[60..64].copy_from_slice(&u32::MAX.to_le_bytes());
        fs::write(&path, bytes).unwrap();
        assert!(matches!(
            read(None),
            Summary::Executable {
                architecture: None,
                ..
            }
        ));
        fs::write(&path, b"MZ").unwrap();
        assert!(matches!(
            read(None),
            Summary::Executable {
                architecture: None,
                ..
            }
        ));
    }

    #[test]
    fn summary_skips_network_device_and_redirected_sources() {
        for path in [
            r"\\example.invalid\share\foo.exe",
            r"\\.\pipe\foo.exe",
            r"C:\nul.exe",
            r"C:\file:stream.exe",
            r"C:\root\..\other.exe",
        ] {
            let file = entry(Path::new(path), Kind::File);
            let result = summary(&TestPlatform, &file, Some(FileId(1, 2)), false, || false);
            assert!(matches!(result, Ok(Summary::Status(_))), "{path}");
        }
        let temp = tempfile::tempdir().unwrap();
        let mut folder = entry(temp.path(), Kind::Directory);
        folder.symlink = true;
        assert!(matches!(
            summary(&TestPlatform, &folder, None, false, || false),
            Ok(Summary::Status(_))
        ));
    }
}

#[test]
fn preview_limits_length_and_can_cancel_between_chunks() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("预览 样本.png");
    let data = vec![123; 65537];
    fs::write(&file, &data).unwrap();
    assert_eq!(
        read_preview(&TestPlatform, &file, data.len(), || false).unwrap(),
        data
    );
    assert_eq!(
        read_preview(&TestPlatform, &file, 65536, || false)
            .unwrap_err()
            .kind(),
        ErrorKind::FileTooLarge
    );
    let checks = Cell::new(0);
    let err = read_preview(&TestPlatform, &file, data.len(), || {
        checks.set(checks.get() + 1);
        checks.get() > 2
    })
    .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Interrupted);
    assert_eq!(fs::read(file).unwrap(), data);
}

#[cfg(windows)]
#[test]
fn large_bmp_uses_a_bounded_thumbnail_and_rechecks_the_source() {
    use std::io::{Read, Seek, Write};
    use xfm_filesystem::preview::large_image_checked;
    use xfm_platform::{LARGE_IMAGE_BYTES, LargeImageFormat, Platform};

    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("静态大图.bmp");
    let length = 54u32 + 4096 * 3072 * 3;
    let mut header = [0u8; 54];
    header[0..2].copy_from_slice(b"BM");
    header[2..6].copy_from_slice(&length.to_le_bytes());
    header[10] = 54;
    header[14] = 40;
    header[18..22].copy_from_slice(&4096u32.to_le_bytes());
    header[22..26].copy_from_slice(&3072u32.to_le_bytes());
    header[26] = 1;
    header[28] = 24;
    let mut file = fs::File::create_new(&path).unwrap();
    file.write_all(&header).unwrap();
    file.set_len(length as u64).unwrap();
    drop(file);
    let id = TestPlatform
        .file_ops()
        .unwrap()
        .inspect(&path)
        .unwrap()
        .stamp
        .id;
    let image = large_image_checked(
        &TestPlatform,
        &path,
        Some(id),
        || false,
        |file| {
            let mut sig = [0; 2];
            file.read_exact(&mut sig).unwrap();
            assert_eq!(&sig, b"BM");
            file.rewind().unwrap();
            TestPlatform.decode_large_preview(file, LargeImageFormat::Bmp, 256)
        },
    )
    .unwrap()
    .unwrap();
    assert_eq!(image.source, (4096, 3072));
    assert_eq!(
        (image.width, image.height, image.bgra.len()),
        (256, 192, 256 * 192 * 4)
    );
    let change = large_image_checked(
        &TestPlatform,
        &path,
        Some(id),
        || false,
        |_| {
            fs::rename(&path, temp.path().join("原件.bmp")).unwrap();
            fs::write(&path, header).unwrap();
        },
    );
    assert_eq!(change.unwrap_err().kind(), ErrorKind::InvalidData);
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_len(LARGE_IMAGE_BYTES as u64 + 1)
        .unwrap();
    for (expected, kind) in [
        (Some(id), ErrorKind::InvalidData),
        (None, ErrorKind::FileTooLarge),
    ] {
        let result: std::io::Result<()> = large_image_checked(
            &TestPlatform,
            &path,
            expected,
            || false,
            |_| panic!("blocked input reached decoder"),
        );
        assert_eq!(result.unwrap_err().kind(), kind);
    }
}

#[test]
fn checked_reads_and_zip_indexes_reject_replacements_with_identical_bytes() {
    use xfm_filesystem::preview::{read_checked, zip_directory_checked};
    use xfm_platform::Platform;
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("样例.zip");
    let mut bytes = [0u8; 22];
    bytes[..4].copy_from_slice(b"PK\x05\x06");
    fs::write(&path, bytes).unwrap();
    let ops = TestPlatform.file_ops().unwrap();
    let expected = Some(ops.inspect(&path).unwrap().stamp.id);
    let read = |id| read_checked(&TestPlatform, &path, id, bytes.len(), || false);
    let index = |id| zip_directory_checked(&TestPlatform, &path, id, || false);
    assert_eq!(read(expected).unwrap(), bytes);
    assert_eq!(index(expected).unwrap(), bytes);
    fs::rename(&path, root.path().join("原件.zip")).unwrap();
    fs::write(&path, bytes).unwrap();
    assert_eq!(read(expected).unwrap_err().kind(), ErrorKind::InvalidData);
    assert_eq!(index(expected).unwrap_err().kind(), ErrorKind::InvalidData);
    assert_eq!(read(None).unwrap(), bytes);
    assert_eq!(index(None).unwrap(), bytes);
}

#[test]
fn zip_directory_reads_only_central_records_and_rebases_in_memory() {
    use std::io::{Seek, SeekFrom, Write};
    use xfm_filesystem::preview::zip_directory;
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("索引.zip");
    let mut file = fs::File::create_new(&path).unwrap();
    let offset = 40 * 1024 * 1024u32;
    file.seek(SeekFrom::Start(offset.into())).unwrap();
    let mut index = b"PK\x01\x02".to_vec();
    index.resize(46, 0);
    index[28] = 1;
    index.push(b'a');
    file.write_all(&index).unwrap();
    let mut tail = b"PK\x05\x06\x00\x00\x00\x00\x01\x00\x01\x00".to_vec();
    tail.extend((index.len() as u32).to_le_bytes());
    tail.extend(offset.to_le_bytes());
    tail.extend(b"\x03\x00abc");
    file.write_all(&tail).unwrap();
    drop(file);
    let data = zip_directory(&TestPlatform, &path, || false).unwrap();
    assert_eq!(&data[..index.len()], &index);
    assert_eq!(&data[data.len() - 6..], &[0; 6]);
    assert_eq!(
        fs::metadata(&path).unwrap().len(),
        u64::from(offset) + (tail.len() + index.len()) as u64
    );
    fs::write(&path, b"PK\x05\x06").unwrap();
    assert!(zip_directory(&TestPlatform, &path, || false).is_err());
}

#[cfg(target_os = "macos")]
#[test]
fn rejects_links_and_placeholder_names() {
    use xfm_platform::{Platform, PreviewAccess};
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("样本.txt");
    fs::write(&file, b"sample").unwrap();
    let link = root.path().join("link.txt");
    std::os::unix::fs::symlink(&file, &link).unwrap();
    assert_eq!(TestPlatform.preview_access(&link), PreviewAccess::Link);
    assert!(read_preview(&TestPlatform, &link, 256, || false).is_err());
    let placeholder = root.path().join(".sample.icloud");
    fs::write(&placeholder, b"placeholder").unwrap();
    assert_eq!(
        TestPlatform.preview_access(&placeholder),
        PreviewAccess::Placeholder
    );
}

#[cfg(windows)]
#[test]
#[ignore = "需要本机 SMB 共享和 XFM_SMB_PREVIEW_SAMPLE 指向只读测试图片"]
fn explicit_smb_preview_reads_decodes_and_cancels() {
    use xfm_platform::{Platform, PreviewAccess};
    let sample = std::path::PathBuf::from(std::env::var_os("XFM_SMB_PREVIEW_SAMPLE").unwrap());
    assert_eq!(TestPlatform.preview_access(&sample), PreviewAccess::Network);
    let read = read_preview(&TestPlatform, &sample, 32 * 1024 * 1024, || false).unwrap();
    let bitmap = TestPlatform.decode_preview(&read, 256).unwrap();
    assert!(bitmap.width > 0 && bitmap.height > 0 && bitmap.width.max(bitmap.height) <= 256);
    assert_eq!(
        read_preview(&TestPlatform, &sample, 32, || false)
            .unwrap_err()
            .kind(),
        ErrorKind::FileTooLarge
    );
    let count = Cell::new(0);
    assert_eq!(
        read_preview(&TestPlatform, &sample, 32 * 1024 * 1024, || {
            count.set(count.get() + 1);
            count.get() > 1
        })
        .unwrap_err()
        .kind(),
        ErrorKind::Interrupted
    );
}
