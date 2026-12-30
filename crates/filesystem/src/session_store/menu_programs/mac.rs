use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Read},
    os::unix::fs::PermissionsExt,
    path::{Component, Path},
    process::{Command, Stdio},
};
use xfm_core::{
    menu_apps::{Command as Action, Target},
    tr,
};

pub fn bundle(path: &Path) -> bool {
    path.extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("app"))
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        tr("请选择本机应用或可执行文件"),
    )
}

// 只在用户绑定和点击时校验本机二进制, 普通右键不读取应用包
pub fn digest(path: &Path) -> io::Result<String> {
    if !path.is_absolute() || path.components().any(|c| c == Component::ParentDir) {
        return Err(invalid());
    }
    let real = path.canonicalize()?;
    let mut hash = Sha256::new();
    hash.update(real.as_os_str().as_encoded_bytes());
    hash.update([0]);
    let binary = if bundle(path) {
        let info = real.join("Contents/Info.plist");
        if !fs::symlink_metadata(&info).is_ok_and(|m| m.is_file() && m.len() <= 4 * 1024 * 1024) {
            return Err(invalid());
        }
        let value = Command::new("/usr/bin/plutil")
            .args(["-extract", "CFBundleExecutable", "raw", "-o", "-"])
            .arg(&info)
            .output()?;
        if !value.status.success() {
            return Err(invalid());
        }
        let text = std::str::from_utf8(&value.stdout)
            .map_err(|_| invalid())?
            .trim_end_matches(['\n', '\r']);
        if text.is_empty() || text.contains('/') || matches!(text, "." | "..") {
            return Err(invalid());
        }
        hash.update(fs::read(&info)?);
        let binary = real.join("Contents/MacOS").join(text).canonicalize()?;
        if !binary.starts_with(&real) {
            return Err(invalid());
        }
        binary
    } else {
        real
    };
    if !fs::symlink_metadata(&binary)?.is_file() {
        return Err(invalid());
    }
    let mut file = fs::File::open(binary)?;
    let m = file.metadata()?;
    if !m.is_file() || m.permissions().mode() & 0o111 == 0 {
        return Err(invalid());
    }
    let mut buf = [0u8; 65536];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

pub fn run(action: &Action, targets: &[Target<'_>], blank: bool) -> io::Result<()> {
    if !action.valid()
        || action.template
        || targets.iter().any(|item| {
            !item.path.is_absolute()
                || fs::symlink_metadata(item.path).is_err()
                || item.path.is_dir() != item.folder
        })
    {
        return Err(invalid());
    }
    let args = action.expand(targets, blank).ok_or_else(invalid)?;
    if digest(&action.program)? != action.digest {
        return Err(io::Error::other(tr("应用已更改, 请重新选择并保存")));
    }
    // 打开文件走 Launch Services. 自定义参数逐项传入, 不经 shell 拼接
    let mut cmd = if bundle(&action.program) {
        let mut open = Command::new("/usr/bin/open");
        if action.args == ["{files}"] || action.args == ["{file}"] {
            open.arg("-a").arg(&action.program);
        } else {
            open.args(["-n", "-a"]).arg(&action.program).arg("--args");
        }
        open
    } else {
        Command::new(&action.program)
    };
    let target = targets[0];
    let here = if target.folder {
        target.path
    } else {
        target.path.parent().ok_or_else(invalid)?
    };
    let status = cmd
        .args(args)
        .current_dir(here)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    if !status.success() {
        return Err(io::Error::other(tr("无法执行自定义命令")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn changed_binary_is_not_run_and_arguments_are_literal() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("example");
        let path = dir.path().join("a b; echo test");
        fs::write(&path, "sample").unwrap();
        fs::write(&program, "#!/bin/sh\nprintf '%s' \"$1\" > received\n").unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
        let mut a = Action::custom(program.clone());
        a.id = 1;
        a.digest = digest(&program).unwrap();
        let targets = [Target {
            path: &path,
            folder: false,
        }];
        run(&a, &targets, false).unwrap();
        assert_eq!(
            fs::read(dir.path().join("received")).unwrap(),
            path.as_os_str().as_encoded_bytes()
        );
        fs::write(&program, "#!/bin/sh\nexit 0\n").unwrap();
        assert!(run(&a, &targets, false).is_err());
    }
}
