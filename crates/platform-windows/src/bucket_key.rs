//! 仅访问 XFM 为本机当前用户创建的通用凭据.
use std::io;
use windows::{
    Win32::{Foundation::ERROR_NOT_FOUND, Security::Credentials::*},
    core::{PCWSTR, PWSTR},
};

fn target(id: &str) -> io::Result<Vec<u16>> {
    if id.len() != 64 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(format!("XFM/Storage/S3/{id}")
        .encode_utf16()
        .chain(Some(0))
        .collect())
}

fn failure(error: windows::core::Error) -> io::Error {
    if error.code() == ERROR_NOT_FOUND.to_hresult() {
        io::ErrorKind::NotFound.into()
    } else {
        io::ErrorKind::PermissionDenied.into()
    }
}

pub(super) fn set(id: &str, data: Option<&[u8]>) -> io::Result<()> {
    let mut name = target(id)?;
    let Some(data) = data else {
        // 指针仅在调用中借用, 名称通过固定前缀限制到当前应用.
        return match unsafe { CredDeleteW(PCWSTR(name.as_ptr()), CRED_TYPE_GENERIC, None) }
            .map_err(failure)
        {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        };
    };
    if data.is_empty() || data.len() > 2560 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let record = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: PWSTR(name.as_mut_ptr()),
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        CredentialBlobSize: data.len() as u32,
        CredentialBlob: data.as_ptr().cast_mut(),
        ..Default::default()
    };
    // CredWriteW 同步复制只读记录. 名称和字节缓冲区均活到调用结束.
    unsafe { CredWriteW(&record, 0) }.map_err(failure)
}

pub(super) fn read(id: &str) -> io::Result<Vec<u8>> {
    let name = target(id)?;
    let mut raw = std::ptr::null_mut();
    // 成功后系统返回一块连续分配的记录, 复制前检查长度, 仅对首地址调用一次 CredFree.
    unsafe {
        CredReadW(PCWSTR(name.as_ptr()), CRED_TYPE_GENERIC, None, &mut raw).map_err(failure)?;
        let c = raw.as_ref().ok_or(io::ErrorKind::InvalidData)?;
        let n = c.CredentialBlobSize as usize;
        let value = if c.CredentialBlob.is_null() || !(1..=2560).contains(&n) {
            Err(io::ErrorKind::InvalidData.into())
        } else {
            Ok(std::slice::from_raw_parts(c.CredentialBlob, n).to_vec())
        };
        CredFree(raw.cast());
        value
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_foreign_targets() {
        assert!(target("XFM/foo").is_err());
        assert!(target(&"/".repeat(64)).is_err());
    }
    #[test]
    #[ignore = "仅用全新随机名和虚构数据验证当前用户凭据管理器"]
    fn roundtrip_temporary_record() {
        let file = tempfile::NamedTempFile::new().unwrap();
        use sha2::{Digest, Sha256};
        let bytes = Sha256::digest(file.path().as_os_str().as_encoded_bytes());
        let id: String = bytes.iter().map(|v| format!("{v:02x}")).collect();
        assert_eq!(read(&id).unwrap_err().kind(), io::ErrorKind::NotFound);
        set(&id, Some(b"xfm-test")).unwrap();
        let value = read(&id);
        set(&id, None).unwrap();
        assert_eq!(value.unwrap(), b"xfm-test");
        assert_eq!(read(&id).unwrap_err().kind(), io::ErrorKind::NotFound);
    }
}
