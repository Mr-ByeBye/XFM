//! 只在本次进程内持有授权, 不从磁盘反序列化安装指令
use super::*;
use std::{
    ffi::CString,
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, PermissionsExt},
    },
};
use tempfile::TempDir;

const EXE: &str = "Contents/MacOS/XFM";

fn run(cmd: &mut Command) -> io::Result<()> {
    let status = cmd.stdin(Stdio::null()).stdout(Stdio::null()).status()?;
    if status.success() {
        Ok(())
    } else {
        Err(invalid())
    }
}

fn check_bundle(app: &Path, tag: &str) -> io::Result<()> {
    let exe = app.join(EXE);
    if !app.symlink_metadata()?.is_dir()
        || !exe.symlink_metadata()?.is_file()
        || exe.canonicalize()? != exe
        || exe.metadata()?.mode() & 0o111 == 0
    {
        return Err(invalid());
    }
    let plist = app.join("Contents/Info.plist");
    let get = |key: &str| -> io::Result<String> {
        let out = Command::new("/usr/bin/plutil")
            .args(["-extract", key, "raw", "-o", "-"])
            .arg(&plist)
            .output()?;
        if !out.status.success() {
            return Err(invalid());
        }
        Ok(String::from_utf8(out.stdout)
            .map_err(|_| invalid())?
            .trim()
            .to_owned())
    };
    if get("CFBundleIdentifier")? != "com.mobius.xfm"
        || get("CFBundleExecutable")? != "XFM"
        || !valid_tag(tag)
        || get("CFBundleVersion")?
            != format!(
                "{}.{}.{}",
                &tag[1..5],
                tag[5..9].parse::<u32>().map_err(|_| invalid())?,
                tag[9..].parse::<u32>().map_err(|_| invalid())?
            )
    {
        return Err(invalid());
    }
    run(Command::new("/usr/bin/codesign")
        .args(["--verify", "--deep", "--strict"])
        .arg(app))?;
    // 发布包只支持原生 ARM64, 避免依赖开发者命令行工具
    let mut header = [0; 8];
    fs::File::open(exe)?.read_exact(&mut header)?;
    if header != [0xcf, 0xfa, 0xed, 0xfe, 12, 0, 0, 1] {
        return Err(invalid());
    }
    Ok(())
}

fn copy_image(r: &Release, image: &Path, to: &Path) -> io::Result<()> {
    let data = load(image, r.size)?;
    r.verify(&data)?;
    let scratch = tempfile::tempdir()?;
    let private = scratch.path().join("release.dmg");
    save(&private, &data)?;
    let mount = scratch.path().join("volume");
    fs::create_dir(&mount)?;
    run(Command::new("/usr/bin/hdiutil")
        .args([
            "attach",
            "-readonly",
            "-nobrowse",
            "-noautoopen",
            "-mountpoint",
        ])
        .arg(&mount)
        .arg(&private))?;
    let source = mount.join("XFM.app");
    let copied = source.canonicalize().and_then(|app| {
        if app != mount.canonicalize()?.join("XFM.app") {
            return Err(invalid());
        }
        check_bundle(&app, r.version())?;
        run(Command::new("/usr/bin/ditto").arg(app).arg(to))
    });
    if let Err(e) = run(Command::new("/usr/bin/hdiutil").arg("detach").arg(&mount)) {
        // 不让临时目录清理遍历仍在挂载的卷
        let _ = scratch.keep();
        return Err(e);
    }
    copied?;
    check_bundle(to, r.version())
}

// 检测等待退出期间的应用替换和内容变化, 不在退出时重新读取整个可执行文件
type Stamp = (u64, u64, i64, i64, u64);
fn stamp(path: &Path) -> io::Result<Stamp> {
    let m = path.symlink_metadata()?;
    if !m.is_dir() && !m.is_file() {
        return Err(invalid());
    }
    Ok((m.dev(), m.ino(), m.ctime(), m.ctime_nsec(), m.len()))
}
fn inventory(path: &Path) -> io::Result<std::collections::BTreeMap<PathBuf, Stamp>> {
    let mut items = std::collections::BTreeMap::new();
    let mut pending = vec![path.to_owned()];
    while let Some(dir) = pending.pop() {
        items.insert(dir.clone(), stamp(&dir)?);
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                pending.push(entry.path())
            } else {
                items.insert(entry.path(), stamp(&entry.path())?);
            }
        }
    }
    Ok(items)
}
pub struct MacInstall {
    app: PathBuf,
    previous: [Stamp; 2],
    stage: TempDir,
    verified: std::collections::BTreeMap<PathBuf, Stamp>,
}
fn identity(app: &Path) -> io::Result<[Stamp; 2]> {
    Ok([stamp(app)?, stamp(&app.join(EXE))?])
}

pub fn prepare_mac(r: &Release, image: &Path) -> io::Result<MacInstall> {
    let exe = std::env::current_exe()?.canonicalize()?;
    let app = exe.ancestors().nth(3).ok_or_else(invalid)?;
    if !cfg!(target_arch = "aarch64")
        || !app.ends_with("XFM.app")
        || app.join(EXE) != exe
        || r.version() <= version().as_str()
    {
        return Err(invalid());
    }
    stage(r, image, app)
}
fn stage(r: &Release, image: &Path, app: &Path) -> io::Result<MacInstall> {
    let previous = identity(app)?;
    check_bundle(app, &version())?;
    let stage = tempfile::Builder::new()
        .prefix(".xfm-update-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(app.parent().ok_or_else(invalid)?)?;
    let candidate = stage.path().join("XFM.app");
    copy_image(r, image, &candidate)?;
    let verified = inventory(&candidate)?;
    Ok(MacInstall {
        app: app.to_owned(),
        previous,
        stage,
        verified,
    })
}
fn swap(a: &Path, b: &Path) -> io::Result<()> {
    let a = CString::new(a.as_os_str().as_bytes()).map_err(|_| invalid())?;
    let b = CString::new(b.as_os_str().as_bytes()).map_err(|_| invalid())?;
    // SAFETY: 两个路径的 C 字符串在同步系统调用期间有效, 内核不保留指针
    if unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_SWAP) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}
impl MacInstall {
    pub fn install(self) -> io::Result<PathBuf> {
        let candidate = self.stage.path().join("XFM.app");
        if identity(&self.app)? != self.previous || inventory(&candidate)? != self.verified {
            return Err(invalid());
        }
        // 在交换之前解除临时目录清理, 防止意外删除旧版
        let _ = self.stage.keep();
        swap(&self.app, &candidate)?;
        Ok(candidate)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "requires a packaged ARM64 DMG"]
    fn packaged_mac_update() {
        let image = PathBuf::from(std::env::var_os("XFM_TEST_DMG").unwrap());
        let data = fs::read(&image).unwrap();
        let mut r = release(
            &version(),
            image.file_name().unwrap().to_str().unwrap(),
            &hash(&data),
            data.len() as u64,
        )
        .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().canonicalize().unwrap().join("XFM.app");
        copy_image(&r, &image, &app).unwrap();
        let old = identity(&app).unwrap();
        assert!(prepare_mac(&r, &image).is_err());
        let plan = stage(&r, &image, &app).unwrap();
        fs::write(plan.stage.path().join("XFM.app/extra"), b"changed").unwrap();
        assert!(plan.install().is_err());
        assert_eq!(old, identity(&app).unwrap());
        let backup = stage(&r, &image, &app).unwrap().install().unwrap();
        assert_ne!(identity(&app).unwrap()[0].1, old[0].1);
        check_bundle(&app, &version()).unwrap();
        swap(&app, &backup).unwrap();
        assert_eq!(identity(&app).unwrap()[0].1, old[0].1);
        r.digest = "0".repeat(64);
        assert!(stage(&r, &image, &app).is_err());
    }
}
