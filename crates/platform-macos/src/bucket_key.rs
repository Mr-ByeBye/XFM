//! 仅在后台任务中按连接读取本用户的钥匙串. 不枚举条目, 不回退到配置文件.
use security_framework::{base::Error, passwords};
use std::io;

#[cfg(not(test))]
const SERVICE: &str = "XFM/Storage/S3";
#[cfg(test)]
const SERVICE: &str = "XFM/Storage/IntegrationTest";

fn validate(id: &str) -> io::Result<()> {
    if id.len() == 64 && id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        Ok(())
    } else {
        Err(io::ErrorKind::InvalidInput.into())
    }
}

fn failure(e: Error) -> io::Error {
    match e.code() {
        -25300 => io::ErrorKind::NotFound.into(),
        -128 => io::ErrorKind::Interrupted.into(),
        -25293 | -25308 => io::ErrorKind::PermissionDenied.into(),
        _ => io::Error::other(e),
    }
}

pub(super) fn get(id: &str) -> io::Result<Vec<u8>> {
    validate(id)?;
    passwords::get_generic_password(SERVICE, id).map_err(failure)
}

pub(super) fn set(id: &str, data: Option<&[u8]>) -> io::Result<()> {
    validate(id)?;
    match data {
        Some(bytes) if bytes.is_empty() || bytes.len() > 2560 => {
            Err(io::ErrorKind::InvalidInput.into())
        }
        Some(bytes) => passwords::set_generic_password(SERVICE, id, bytes).map_err(failure),
        None => match passwords::delete_generic_password(SERVICE, id).map_err(failure) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        },
    }
}

#[test]
fn rejects_invalid_targets_before_contacting_keychain() {
    assert_eq!(get("").unwrap_err().kind(), io::ErrorKind::InvalidInput);
    assert!(set(&"g".repeat(64), None).is_err());
    assert!(set(&"a".repeat(64), Some(&[])).is_err());
    assert!(set(&"a".repeat(64), Some(&[0; 2561])).is_err());
    assert_eq!(
        failure(Error::from_code(-25308)).kind(),
        io::ErrorKind::PermissionDenied
    );
}

#[test]
#[ignore = "需要已解锁的测试用户钥匙串, 仅使用独立服务下的临时样本"]
fn keychain_roundtrip() -> io::Result<()> {
    let id = format!(
        "{:064x}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    assert!(matches!(get(&id), Err(e) if e.kind() == io::ErrorKind::NotFound));
    set(&id, Some(b"sample-a"))?;
    let result = (|| -> io::Result<bool> {
        let first = get(&id)?;
        set(&id, Some(b"sample-b"))?;
        Ok(first == b"sample-a" && get(&id)? == b"sample-b")
    })();
    set(&id, None)?;
    assert!(result?);
    assert!(matches!(get(&id), Err(e) if e.kind() == io::ErrorKind::NotFound));
    set(&id, None)
}
