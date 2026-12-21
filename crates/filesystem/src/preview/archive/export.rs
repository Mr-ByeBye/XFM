//! 仅从核验过的句柄读取指定成员. 不向解压库提供目标路径, 不恢复链接或权限.
use super::*;
use std::{
    io::{ErrorKind::InvalidData, Write},
    sync::atomic::AtomicBool,
};
use xfm_platform::PortableEntry;
fn check(name: &str, item: &PortableEntry, size: u64) -> io::Result<()> {
    if item.bytes != Some(size) || name.rsplit(['/', '\\']).next() != Some(&item.name) {
        return Err(InvalidData.into());
    }
    for part in name.split(['/', '\\']) {
        crate::validate_component(part.as_ref())?
    }
    Ok(())
}
fn decode(bytes: &[u8]) -> std::borrow::Cow<'_, str> {
    match std::str::from_utf8(bytes) {
        Ok(s) => s.into(),
        Err(_) => encoding_rs::GB18030.decode(bytes).0,
    }
}
pub fn read_member(
    file: File,
    ext: &str,
    item: &PortableEntry,
    cancel: &AtomicBool,
    out: &mut dyn Write,
) -> io::Result<()> {
    let i = item.id.parse::<usize>().map_err(|_| InvalidData)?;
    let size = item.bytes.ok_or(InvalidData)?;
    if size > 1 << 30 || i >= MAX_ENTRIES {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    let cancelled = || {
        if cancel.load(Ordering::Acquire) {
            Err(io::ErrorKind::Interrupted)
        } else {
            Ok(())
        }
    };
    cancelled()?;
    let mut buf = vec![0u8; 128 * 1024];
    let mut drain = |input: &mut dyn Read| -> io::Result<()> {
        let mut left = size;
        loop {
            cancelled()?;
            let len = buf.len().min(left as usize + 1);
            let n = input.read(&mut buf[..len])?;
            if n == 0 {
                return if left == 0 {
                    Ok(())
                } else {
                    Err(io::ErrorKind::UnexpectedEof.into())
                };
            }
            left = left.checked_sub(n as u64).ok_or(InvalidData)?;
            out.write_all(&buf[..n])?;
        }
    };
    match ext {
        "rar" => {
            let opts = || {
                rars::ArchiveReadOptions::default()
                    .with_max_header_count(MAX_ENTRIES as u64 + 128)
                    .with_max_header_bytes(HEADER_BYTES as u64)
                    .with_max_reader_workspace_bytes(128 << 20)
                    .with_max_member_output_bytes(1 << 30)
                    .with_max_rar50_dictionary_bytes(64 << 20)
            };
            let archive = rars::ArchiveReader::read_reader_with_options(file, opts())
                .map_err(|_| InvalidData)?;
            let meta = archive.members().nth(i).ok_or(InvalidData)?.meta;
            if meta.is_directory
                || meta.is_split_before
                || meta.is_split_after
                || archive.is_volume()
            {
                return Err(InvalidData.into());
            }
            check(&decode(&meta.name), item, meta.unpacked_size)?;
            let mut input = archive.open_member(i, opts()).map_err(|_| InvalidData)?;
            drain(&mut input)
        }
        "7z" => {
            use sevenz_rust2::{Archive, BlockDecoder, Password};
            let mut file = file;
            let password = Password::empty();
            let archive = Archive::read_with_memory_limit(&mut file, &password, 65536)
                .map_err(|_| InvalidData)?;
            let meta = archive.files.get(i).ok_or(InvalidData)?;
            if meta.is_directory || meta.is_anti_item || archive.files.len() > MAX_ENTRIES {
                return Err(InvalidData.into());
            }
            check(&meta.name, item, meta.size)?;
            if !meta.has_stream {
                return if meta.size == 0 {
                    Ok(())
                } else {
                    Err(InvalidData.into())
                };
            }
            // 文件表还包含目录和空文件, 不能用解码回调次数推断成员序号.
            let block = archive
                .stream_map
                .file_block_index
                .get(i)
                .copied()
                .flatten()
                .ok_or(InvalidData)?;
            let mut found = Err(InvalidData.into());
            BlockDecoder::new_with_memory_limit(1, 65536, block, &archive, &password, &mut file)
                .for_each_entries(&mut |entry, input| {
                    if cancel.load(Ordering::Acquire) {
                        found = Err(io::ErrorKind::Interrupted.into());
                        return Ok(false);
                    }
                    if std::ptr::eq(entry, meta) {
                        found = drain(input);
                        return Ok(false);
                    }
                    Ok(true)
                })
                .map_err(|_| InvalidData)?;
            found
        }
        "zip" | "jar" | "apk" | "epub" | "cbz" => {
            use futures_lite::{
                future::block_on,
                io::{AssertAsync, AsyncReadExt, BufReader},
            };
            block_on(async {
                let mut zip = async_zip::base::read::seek::ZipFileReader::new(BufReader::new(
                    AssertAsync::new(file),
                ))
                .await
                .map_err(|_| InvalidData)?;
                let e = zip.file().entries().get(i).ok_or(InvalidData)?;
                check(
                    &decode(e.filename().as_bytes()),
                    item,
                    e.uncompressed_size(),
                )?;
                if e.unix_permissions()
                    .is_some_and(|m| m & 0o170000 == 0o120000)
                {
                    return Err(InvalidData.into());
                }
                let crc = e.crc32();
                let mut stream = zip.reader_with_entry(i).await.map_err(|_| InvalidData)?;
                let mut left = size;
                loop {
                    cancelled()?;
                    let len = buf.len().min(left as usize + 1);
                    let n = stream.read(&mut buf[..len]).await?;
                    if n == 0 {
                        break;
                    }
                    left = left.checked_sub(n as u64).ok_or(InvalidData)?;
                    out.write_all(&buf[..n])?;
                }
                if left != 0 || stream.compute_hash() != crc {
                    return Err(InvalidData.into());
                }
                Ok(())
            })
        }
        _ => Err(io::ErrorKind::Unsupported.into()),
    }
}
