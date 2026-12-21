//! 短小的强制 ZIP64 样本, 不在常规测试中写出数 GiB 的临时文件
use super::*;
use crate::zip_format::{self, Directory, put16, put32};
use flate2::{Compression, write::DeflateEncoder};
use std::io::Cursor;
static ACTIVE: AtomicBool = AtomicBool::new(false);
const RUN: &AtomicBool = &ACTIVE;

fn fixture() -> (Vec<u8>, Vec<u8>) {
    // 独立拼装 local ZIP64 + 64 位描述符 + 带偏移的中央记录, 有意用不压缩的 Deflate 块
    let name = b"first.bin";
    let body = b"archive".repeat(1000);
    let crc = crc32fast::hash(&body);
    let mut encoder = DeflateEncoder::new(Vec::new(), Compression::none());
    encoder.write_all(&body).unwrap();
    let packed = encoder.finish().unwrap();
    let mut local = [0u8; 30];
    local[..4].copy_from_slice(b"PK\x03\x04");
    put16(&mut local, 4, 45);
    put16(&mut local, 6, 8);
    put16(&mut local, 8, 8);
    local[18..26].fill(255);
    put16(&mut local, 26, name.len() as u16);
    put16(&mut local, 28, 20);
    let mut bytes = local.to_vec();
    bytes.extend(name);
    bytes.extend([1, 0, 16, 0]);
    bytes.extend([0; 16]);
    bytes.extend(&packed);
    bytes.extend(b"PK\x07\x08");
    bytes.extend(crc.to_le_bytes());
    bytes.extend((packed.len() as u64).to_le_bytes());
    bytes.extend((body.len() as u64).to_le_bytes());
    let offset = bytes.len() as u64;
    let mut central = [0; 46];
    central[..4].copy_from_slice(b"PK\x01\x02");
    central[6..32].copy_from_slice(&local[4..30]);
    put32(&mut central, 16, crc);
    put16(&mut central, 30, 28);
    put16(&mut central, 32, 4);
    put32(&mut central, 42, u32::MAX);
    bytes.extend(central);
    bytes.extend(name);
    bytes.extend([1, 0, 24, 0]);
    bytes.extend((body.len() as u64).to_le_bytes());
    bytes.extend((packed.len() as u64).to_le_bytes());
    bytes.extend(0u64.to_le_bytes());
    bytes.extend(b"memo");
    let size = bytes.len() as u64 - offset;
    zip_format::finish(&mut bytes, offset, size, 1, b"archive", true).unwrap();
    (bytes, packed)
}

#[test]
fn forced_zip64_roundtrip_keeps_raw_data_descriptor_and_comments() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("forced.zip");
    let (original, packed) = fixture();
    fs::write(&path, &original).unwrap();
    let index = Directory::read(&mut Cursor::new(&original), &|| false)
        .unwrap()
        .image()
        .unwrap();
    let view = crate::preview::zip_members(&index, || false).unwrap();
    assert_eq!(view.entries[0].size, 7000);
    assert_eq!(view.entries[0].packed, Some(packed.len() as u64));
    let mut plan = Plan::open(path.clone()).unwrap();
    plan.change(Some(0), "长名称.bin".into(), None).unwrap();
    let new = dir.path().join("new.txt");
    fs::write(&new, b"more").unwrap();
    plan.add_files("", vec![new]).unwrap();
    let mut plan = plan.commit(RUN).unwrap();
    assert_eq!(plan.member(0, RUN).unwrap(), b"archive".repeat(1000));
    let bytes = fs::read(&path).unwrap();
    let a = metadata::Archive::read(&mut fs::File::open(&path).unwrap(), RUN).unwrap();
    assert!(a.zip64);
    assert_eq!(a.comment, b"archive");
    let e = &a.entries[0];
    assert_eq!(e.record.comment, b"memo");
    assert_eq!(&bytes[e.start as usize..e.end as usize - 24], packed);
    assert_eq!(a.entries[1].record.offset, e.end);
    assert_eq!(plan.member(1, RUN).unwrap(), b"more");
    let replacement = dir.path().join("replacement");
    fs::write(&replacement, b"replacement").unwrap();
    plan.change(Some(0), "长名称.bin".into(), Some(replacement))
        .unwrap();
    let updated = plan.commit(RUN).unwrap();
    assert_eq!(updated.member(0, RUN).unwrap(), b"replacement");
    let a = metadata::Archive::read(&mut fs::File::open(&path).unwrap(), RUN).unwrap();
    assert_eq!(a.entries[0].record.comment, b"memo");
}

#[test]
fn rejects_bad_offsets_counts_and_descriptors_without_modifying_source() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bad.zip");
    let (bytes, _) = fixture();
    let cd = Directory::read(&mut Cursor::new(&bytes), &|| false)
        .unwrap()
        .offset as usize;
    let end = bytes.len() - 7 - 22 - 76;
    for at in [
        cd - 1,
        cd + 46 + 9 + 20,
        end + 32,
        end + 48,
        end + 56 + 8,
        end + 56 + 16,
    ] {
        let mut b = bytes.clone();
        b[at] ^= 1;
        fs::write(&path, &b).unwrap();
        assert!(Plan::open(path.clone()).is_err(), "position {at}");
        assert_eq!(fs::read(&path).unwrap(), b);
    }
    let mut impossible = bytes;
    impossible[end + 24..end + 40].fill(255);
    impossible[end + 76 + 8..end + 76 + 12].fill(255);
    assert!(Directory::read(&mut Cursor::new(impossible), &|| false).is_err());
}

#[test]
fn zip64_by_count_accepts_more_than_65535_members() {
    let mut directory = Vec::new();
    let mut bytes = Vec::new();
    let n = 65536;
    for i in 0..n {
        let name = i.to_string();
        let (mut l, mut r) = metadata::added(&name, 0, 0, 0, None, std::time::UNIX_EPOCH).unwrap();
        put16(&mut l, 8, 0);
        put16(&mut r.head, 10, 0);
        metadata::append(r, bytes.len() as u64, &mut directory).unwrap();
        bytes.extend(l);
    }
    let offset = bytes.len() as u64;
    let size = directory.len() as u64;
    bytes.extend(directory);
    zip_format::finish(&mut bytes, offset, size, n, &[], false).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("many.zip");
    fs::write(&path, &bytes).unwrap();
    let index = crate::preview::zip_members(&bytes, || false).unwrap();
    assert_eq!(index.entries.len(), n);
    let mut plan = Plan::open(path).unwrap();
    plan.change(Some(n - 1), "last".into(), None).unwrap();
    let result = plan.commit(RUN).unwrap();
    assert_eq!(result.items[n - 1].name, "last");
}

#[test]
fn changed_identity_blocks_overwrite_even_when_bytes_are_equal() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("original.zip");
    let (bytes, _) = fixture();
    fs::write(&path, &bytes).unwrap();
    let mut plan = Plan::open(path.clone()).unwrap();
    plan.change(Some(0), "changed.bin".into(), None).unwrap();
    fs::rename(&path, dir.path().join("moved.zip")).unwrap();
    fs::write(&path, &bytes).unwrap();
    assert!(plan.commit(RUN).is_err());
    assert_eq!(fs::read(&path).unwrap(), bytes);
    let mut fresh = Plan::open(path.clone()).unwrap();
    let source = dir.path().join("added.txt");
    fs::write(&source, b"added").unwrap();
    fresh.add_files("", vec![source.clone()]).unwrap();
    fs::rename(&source, dir.path().join("old.txt")).unwrap();
    fs::write(&source, b"added").unwrap();
    assert!(fresh.commit(RUN).is_err());
    assert_eq!(fs::read(&path).unwrap(), bytes);
}

// 写入阶段要覆盖所有旧数据, 包括即将丢弃的段, 文件大小和修改时间完全相同也必须拒绝
#[test]
fn hidden_content_changes_abort_rename_remove_and_replace() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("checked.zip");
    let source = dir.path().join("new.bin");
    fs::write(&source, b"replacement").unwrap();
    let (original, _) = fixture();
    for edit in 0..3 {
        fs::write(&path, &original).unwrap();
        let modified = fs::metadata(&path).unwrap().modified().unwrap();
        let mut plan = Plan::open(path.clone()).unwrap();
        match edit {
            0 => plan.change(Some(0), "renamed.bin".into(), None).unwrap(),
            1 => plan.remove(&[0]).unwrap(),
            _ => plan
                .change(Some(0), "first.bin".into(), Some(source.clone()))
                .unwrap(),
        }
        let mut changed = original.clone();
        let a = metadata::Archive::read(&mut fs::File::open(&path).unwrap(), RUN).unwrap();
        changed[a.entries[0].start as usize + 23] ^= 1;
        fs::write(&path, &changed).unwrap();
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(modified)
            .unwrap();
        assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), modified);
        assert_eq!(plan.commit(RUN).err().unwrap().kind(), InvalidData);
        assert_eq!(fs::read(&path).unwrap(), changed);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    }
}

#[cfg(windows)]
#[test]
fn monitoring_is_shared_by_undo_and_invalidated_by_a_write_through_a_hard_link() {
    use std::io::{Seek, SeekFrom};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("watched.zip");
    let alias = dir.path().join("alias.zip");
    let (bytes, _) = fixture();
    fs::write(&path, &bytes).unwrap();
    fs::hard_link(&path, &alias).unwrap();
    let progress = Progress::default();
    let mut plan = Plan::open_checked(path.clone(), &progress).unwrap();
    if matches!(plan.baseline, stream::Baseline::Watched { .. }) {
        assert_eq!(progress.snapshot().done, 0);
    }
    let undo = plan.clone();
    plan.remove(&[0]).unwrap();
    let mut writer = fs::File::options().write(true).open(alias).unwrap();
    let modified = writer.metadata().unwrap().modified().unwrap();
    writer.seek(SeekFrom::Start(101)).unwrap();
    writer.write_all(&[bytes[101] ^ 1]).unwrap();
    writer.set_modified(modified).unwrap();
    drop(writer);
    assert!(undo.member(0, RUN).is_err());
    assert_eq!(plan.commit(RUN).err().unwrap().kind(), InvalidData);
    assert_eq!(fs::read(&path).unwrap()[101], bytes[101] ^ 1);
}

#[cfg(windows)]
#[test]
fn unavailable_watch_uses_full_digest_including_removed_members() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("fallback.zip");
    let (mut bytes, packed) = fixture();
    fs::write(&path, &bytes).unwrap();
    let writer = fs::File::options().write(true).open(&path).unwrap();
    let progress = Progress::default();
    let mut plan = Plan::open_checked(path.clone(), &progress).unwrap();
    assert!(matches!(plan.baseline, stream::Baseline::Full(_)));
    assert_eq!(progress.snapshot().done, packed.len() as u64 + 24);
    drop(writer);
    plan.remove(&[0]).unwrap();
    bytes[101] ^= 1;
    fs::write(&path, &bytes).unwrap();
    assert_eq!(plan.commit(RUN).err().unwrap().kind(), InvalidData);
    assert_eq!(fs::read(path).unwrap(), bytes);
}

#[test]
fn valid_but_changed_local_header_directory_and_footer_are_all_detected() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("changed.zip");
    let (original, _) = fixture();
    fs::write(&path, &original).unwrap();
    let mut plan = Plan::open(path.clone()).unwrap();
    plan.change(Some(0), "renamed.bin".into(), None).unwrap();
    let central = Directory::read(&mut Cursor::new(&original), &|| false)
        .unwrap()
        .offset as usize;
    let memo = original.windows(4).position(|s| s == b"memo").unwrap();
    for at in [10, central + 12, memo, original.len() - 1] {
        let mut changed = original.clone();
        changed[at] ^= 1;
        fs::write(&path, &changed).unwrap();
        assert!(Plan::open(path.clone()).is_ok(), "valid metadata at {at}");
        assert_eq!(plan.commit(RUN).err().unwrap().kind(), InvalidData);
        assert_eq!(fs::read(&path).unwrap(), changed);
    }
}

#[test]
fn physical_order_can_differ_from_directory_order_and_survive_second_save() {
    use async_zip::{ZipEntryBuilder, base::write::ZipFileWriter};
    use futures_lite::future::block_on;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("reordered.zip");
    let mut writer = ZipFileWriter::new(Vec::new());
    for (name, data) in [
        ("a.txt", b"first".as_slice()),
        ("b.txt", b"second".as_slice()),
    ] {
        let entry = ZipEntryBuilder::new(name.into(), async_zip::Compression::Deflate);
        block_on(writer.write_entry_whole(entry, data)).unwrap();
    }
    let mut bytes = block_on(writer.close()).unwrap();
    let index = Directory::read(&mut Cursor::new(&bytes), &|| false).unwrap();
    let at = index.offset as usize;
    bytes[at..at + index.data.len()].rotate_left(index.data.len() / 2);
    fs::write(&path, bytes).unwrap();
    let mut plan = Plan::open(path.clone()).unwrap();
    assert_eq!(plan.items[0].name, "b.txt");
    plan.change(Some(0), "copy.txt".into(), None).unwrap();
    let mut saved = plan.commit(RUN).unwrap();
    assert_eq!(saved.member(0, RUN).unwrap(), b"second");
    saved.remove(&[0]).unwrap();
    let next = saved.commit(RUN).unwrap();
    assert_eq!(next.member(0, RUN).unwrap(), b"first");
    assert_eq!(Plan::open(path).unwrap().items[0].name, "a.txt");
}
