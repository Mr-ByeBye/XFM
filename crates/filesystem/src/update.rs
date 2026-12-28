//! 发布源固定为 XFM. 不运行下载包提供的脚本, 不接受响应中的外部 URL.
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use tempfile::NamedTempFile;

#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
pub use mac::{MacInstall, prepare_mac};
#[cfg(windows)]
mod install;
#[cfg(windows)]
pub use install::{Installation, schedule, startup};

const API: &str = "https://api.github.com/repos/Mr-ByeBye/XFM/releases?per_page=30";
const LIMIT: u64 = 128 * 1024 * 1024;
#[cfg(windows)]
const PLATFORM: &str = "Windows-x64.zip";
#[cfg(target_os = "macos")]
const PLATFORM: &str = "macOS-arm64.dmg";

#[derive(Clone, Debug)]
pub struct Release {
    tag: String,
    name: String,
    digest: String,
    size: u64,
}
impl Release {
    pub fn version(&self) -> &str {
        &self.tag
    }
    fn verify(&self, bytes: &[u8]) -> io::Result<()> {
        if bytes.len() as u64 != self.size || hash(bytes) != self.digest {
            return Err(invalid());
        }
        Ok(())
    }
}
pub(crate) fn hash(bytes: &[u8]) -> String {
    use std::fmt::Write;
    Sha256::digest(bytes)
        .iter()
        .fold(String::with_capacity(64), |mut s, b| {
            let _ = write!(s, "{b:02x}");
            s
        })
}
pub fn version() -> String {
    format!(
        "v{}{:0>4}{:0>2}",
        env!("CARGO_PKG_VERSION_MAJOR"),
        env!("CARGO_PKG_VERSION_MINOR"),
        env!("CARGO_PKG_VERSION_PATCH")
    )
}
fn invalid() -> io::Error {
    io::Error::from(io::ErrorKind::InvalidData)
}
fn valid_tag(tag: &str) -> bool {
    tag.len() == 11 && tag.starts_with('v') && tag[1..].bytes().all(|v| v.is_ascii_digit())
}
// 附件名同时用于下载地址和本地路径. 只允许当前版本及平台的完整文件名,
// 预览序号仅为旧包兼容, 不参与版本比较.
fn package_name(tag: &str, name: &str) -> bool {
    let Some(prefix) = name.strip_suffix(&format!("-{tag}-{PLATFORM}")) else {
        return false;
    };
    matches!(prefix, "XFM" | "XFM-Preview")
        || prefix
            .strip_prefix("XFM-Preview-")
            .is_some_and(|n| (1..=6).contains(&n.len()) && n.bytes().all(|v| v.is_ascii_digit()))
}
fn release(tag: &str, name: &str, digest: &str, size: u64) -> io::Result<Release> {
    if !valid_tag(tag)
        || !package_name(tag, name)
        || !(1..=LIMIT).contains(&size)
        || digest.len() != 64
        || !digest.bytes().all(|v| v.is_ascii_hexdigit())
    {
        return Err(invalid());
    }
    Ok(Release {
        tag: tag.into(),
        name: name.into(),
        digest: digest.to_ascii_lowercase(),
        size,
    })
}
fn latest(bytes: &[u8], current: &str) -> io::Result<Option<Release>> {
    let data: Value = serde_json::from_slice(bytes)?;
    let releases = data.as_array().ok_or_else(invalid)?;
    let Some((tag, entry)) = releases
        .iter()
        .filter(|r| r["draft"] == false && r["prerelease"] != true)
        .filter_map(|r| {
            let tag = r["tag_name"].as_str()?;
            (valid_tag(tag) && tag > current).then_some((tag, r))
        })
        .max_by_key(|(tag, _)| *tag)
    else {
        return Ok(None);
    };
    let mut assets = entry["assets"]
        .as_array()
        .ok_or_else(invalid)?
        .iter()
        .filter(|a| a["name"].as_str().is_some_and(|s| package_name(tag, s)));
    let a = assets.next().ok_or_else(invalid)?;
    // 同一份包可能同时使用新旧文件名. 只有内容一致时才可任选其一.
    if assets.any(|other| other["digest"] != a["digest"] || other["size"] != a["size"]) {
        return Err(invalid());
    }
    release(
        tag,
        a["name"].as_str().ok_or_else(invalid)?,
        a["digest"]
            .as_str()
            .and_then(|s| s.strip_prefix("sha256:"))
            .ok_or_else(invalid)?,
        a["size"].as_u64().ok_or_else(invalid)?,
    )
    .map(Some)
}
fn fetch(
    url: &str,
    limit: u64,
    seconds: &str,
    mut progress: impl FnMut(u8),
) -> io::Result<Vec<u8>> {
    #[cfg(windows)]
    let mut curl = {
        use std::os::windows::process::CommandExt;
        use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
        let mut dir = [0u16; 1024];
        // SAFETY: windows-rs 传递栈上缓冲区及真实长度, 调用结束后不保留指针
        let len = unsafe { GetSystemDirectoryW(Some(&mut dir)) } as usize;
        if len == 0 || len >= dir.len() {
            return Err(invalid());
        }
        let mut c = Command::new(
            PathBuf::from(String::from_utf16(&dir[..len]).map_err(|_| invalid())?).join("curl.exe"),
        );
        c.creation_flags(0x08000000);
        c
    };
    #[cfg(target_os = "macos")]
    let mut curl = Command::new("/usr/bin/curl");
    let mut child = curl
        .args([
            "-q",
            "-fsSL",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--max-redirs",
            "5",
            "--connect-timeout",
            "10",
            "--max-time",
            seconds,
            "--max-filesize",
            &limit.to_string(),
            "--url",
            url,
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut bytes = vec![];
    let read = (|| -> io::Result<u64> {
        let mut stream = child.stdout.take().ok_or_else(invalid)?.take(limit + 1);
        let mut buf = [0u8; 32768];
        let mut last = 0;
        loop {
            let n = stream.read(&mut buf)?;
            if n == 0 {
                break;
            }
            bytes.extend_from_slice(&buf[..n]);
            let percent = (bytes.len() as u64 * 100 / limit).min(99) as u8;
            if percent != last {
                progress(percent);
                last = percent;
            }
        }
        Ok(bytes.len() as u64)
    })();
    if !child.wait()?.success() {
        return Err(io::Error::other("GitHub"));
    }
    if read? > limit {
        return Err(invalid());
    }
    Ok(bytes)
}
pub fn check() -> io::Result<Option<Release>> {
    latest(&fetch(API, 4 * 1024 * 1024, "20", |_| {})?, &version())
}
fn load(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    if !path.symlink_metadata()?.is_file() {
        return Err(invalid());
    }
    let mut buf = Vec::new();
    fs::File::open(path)?
        .take(limit + 1)
        .read_to_end(&mut buf)?;
    if buf.len() as u64 > limit {
        return Err(invalid());
    }
    Ok(buf)
}
fn save(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut tmp = NamedTempFile::new_in(path.parent().ok_or_else(invalid)?)?;
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;
    tmp.persist_noclobber(path)?;
    Ok(())
}
pub fn download(r: &Release, root: &Path) -> io::Result<PathBuf> {
    download_with_progress(r, root, |_| {})
}
pub fn download_with_progress(
    r: &Release,
    root: &Path,
    progress: impl FnMut(u8),
) -> io::Result<PathBuf> {
    let dir = root.join("updates");
    fs::create_dir_all(&dir)?;
    if !dir.symlink_metadata()?.is_dir() {
        return Err(invalid());
    }
    let path = dir.join(&r.name);
    if path.try_exists()? {
        r.verify(&load(&path, r.size)?)?;
    } else {
        let url = format!(
            "https://github.com/Mr-ByeBye/XFM/releases/download/{}/{}",
            r.tag, r.name
        );
        let bytes = fetch(&url, r.size, "180", progress)?;
        r.verify(&bytes)?;
        save(&path, &bytes)?;
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn numbered_and_unnumbered_packages_share_the_same_validation() {
        let tag = "v2026121710";
        let asset = |name: String| json!({"name": name, "size": 3, "digest": format!("sha256:{}", hash(b"abc"))});
        let find = |assets: Vec<Value>| {
            latest(
                json!([{"tag_name":tag,"draft":false,"assets":assets}])
                    .to_string()
                    .as_bytes(),
                "v2026121709",
            )
        };
        let plain = asset(format!("XFM-{tag}-{PLATFORM}"));
        let legacy = asset(format!("XFM-Preview-9-{tag}-{PLATFORM}"));
        for a in [
            plain.clone(),
            legacy.clone(),
            asset(format!("XFM-Preview-{tag}-{PLATFORM}")),
        ] {
            let r = find(vec![asset(format!("Other-{tag}-{PLATFORM}")), a.clone()])
                .unwrap()
                .unwrap();
            assert_eq!(r.name, a["name"]);
            assert!(r.verify(b"abc").is_ok());
            assert!(r.verify(b"abd").is_err());
            assert!(r.verify(b"ab").is_err());
        }
        assert!(find(vec![plain.clone(), legacy.clone()]).unwrap().is_some());
        let mut conflict = legacy.clone();
        conflict["size"] = json!(4);
        assert!(find(vec![plain.clone(), conflict]).is_err());
        let mut conflict = legacy;
        conflict["digest"] = json!(format!("sha256:{}", hash(b"abd")));
        assert!(find(vec![conflict, plain.clone()]).is_err());
        for name in [
            format!("../XFM-{tag}-{PLATFORM}"),
            format!(r"..\XFM-{tag}-{PLATFORM}"),
            format!("XFM-v2026121709-{PLATFORM}"),
            format!("XFM-Preview-x-{tag}-{PLATFORM}"),
            format!("XFM-{tag}-Windows-arm64.zip"),
            format!("XFM-{tag}-{PLATFORM}.bak"),
        ] {
            assert!(find(vec![asset(name.clone())]).is_err(), "{name}");
            assert!(release(tag, &name, &hash(b"abc"), 3).is_err());
        }
        let mut bad = plain;
        bad["digest"] = Value::Null;
        assert!(find(vec![bad]).is_err());
    }
    #[test]
    fn recognizes_previews_and_rejects_unverified_assets() {
        let tag = "v2026121618";
        let mut data = json!([{"tag_name":"v2026121620","draft":true},{"tag_name":tag,"draft":false,"prerelease":true,"assets":[
            {"name":format!("XFM-Preview-5-{tag}-{PLATFORM}"),"size":3,"digest":format!("sha256:{}",hash(b"abc"))}
        ]}]);
        let find = |data: &Value| latest(data.to_string().as_bytes(), "v2026121617");
        assert!(find(&data).unwrap().is_none());
        data[1]["prerelease"] = json!(false);
        let r = find(&data).unwrap().unwrap();
        assert!(r.verify(b"abc").is_ok());
        assert!(r.verify(b"abd").is_err());
        assert!(r.verify(b"ab").is_err());
        assert!(latest(data.to_string().as_bytes(), tag).unwrap().is_none());
        data[1]["assets"][0]["name"] = json!(format!("../../{PLATFORM}"));
        assert!(find(&data).is_err());
        data[1]["assets"][0]["digest"] = Value::Null;
        assert!(find(&data).is_err());
    }
}
