#![cfg(any(windows, target_os = "macos"))]
use std::{env, fs, io::Write, path::Path, thread, time::Instant};
#[cfg(windows)]
use std::{os::windows::ffi::OsStrExt, process::Command};
#[cfg(windows)]
use windows::{
    Win32::Storage::FileSystem::{DeleteFileW, RemoveDirectoryW},
    core::PCWSTR,
};
use xfm_core::DeleteMode;
use xfm_filesystem::{Operation, TaskControl, execute, prepare_delete};
use xfm_platform::FileOps;
#[cfg(target_os = "macos")]
use xfm_platform_macos::Mac as Host;
#[cfg(windows)]
use xfm_platform_windows::Windows as Host;

fn populate(path: &Path, count: usize, flat: bool) {
    fs::create_dir(path).unwrap();
    let groups = if flat { 1 } else { count / 1000 };
    thread::scope(|s| {
        for start in 0..4.min(groups) {
            s.spawn(move || {
                for group in (start..groups).step_by(4) {
                    let dir = if flat {
                        path.to_owned()
                    } else {
                        let dir = path.join(format!("branch-{group:03}"));
                        fs::create_dir(&dir).unwrap();
                        dir
                    };
                    for i in 0..count / groups {
                        fs::File::create_new(dir.join(format!("item-{i:06}.dat")))
                            .unwrap()
                            .write_all(&[42; 64])
                            .unwrap();
                    }
                }
            });
        }
    });
}

// 仅用于新建的两层固定测试树, 不接受任何外部目标路径
#[cfg(windows)]
fn win32(path: &Path) {
    for e in fs::read_dir(path).unwrap() {
        let e = e.unwrap();
        let kind = e.file_type().unwrap();
        if kind.is_dir() {
            win32(&e.path());
        } else {
            assert!(kind.is_file());
            let name: Vec<u16> = e.path().as_os_str().encode_wide().chain([0]).collect();
            // 缓冲区包含终止符, 在同步调用期间有效
            unsafe { DeleteFileW(PCWSTR(name.as_ptr())).unwrap() };
        }
    }
    let name: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    // 所有子项已处理, 缓冲区在同步调用期间有效
    unsafe { RemoveDirectoryW(PCWSTR(name.as_ptr())).unwrap() };
}

fn parallel(path: &Path, n: usize) {
    let entries: Vec<_> = fs::read_dir(path).unwrap().map(|e| e.unwrap()).collect();
    thread::scope(|s| {
        for start in 0..n {
            let entries = &entries;
            s.spawn(move || {
                for e in entries.iter().skip(start).step_by(n) {
                    if e.file_type().unwrap().is_dir() {
                        fs::remove_dir_all(e.path()).unwrap();
                    } else {
                        fs::remove_file(e.path()).unwrap();
                    }
                }
            });
        }
    });
    fs::remove_dir(path).unwrap();
}

#[test]
#[ignore = "Release only, creates temporary data for each trial"]
fn compare_delete() {
    if cfg!(debug_assertions) {
        panic!("run with --release");
    }
    let temp = tempfile::Builder::new()
        .prefix("xfm-delete-")
        .tempdir()
        .unwrap();
    let base = temp.path().canonicalize().unwrap();
    assert_eq!(
        base.parent().unwrap(),
        env::temp_dir().canonicalize().unwrap()
    );
    println!("no_seek_penalty={}", Host.supports_parallel_delete(&base));
    let keep = base.join("keep");
    fs::write(&keep, b"keep").unwrap();
    let path = base.join("tree");
    let methods = env::var("XFM_BENCH_METHODS").unwrap_or_else(|_| {
        if cfg!(windows) {
            "permanent,std,win32,cmd,p2,p4,p8,fast"
        } else {
            "permanent,std,fast"
        }
        .to_owned()
    });
    let mut order: Vec<_> = methods.split(',').collect();
    let rounds: usize = env::var("XFM_BENCH_ROUNDS")
        .unwrap_or_else(|_| "3".into())
        .parse()
        .unwrap();
    let cases = env::var("XFM_BENCH_CASES").unwrap_or_else(|_| "10000,100000".into());
    for case in cases.split(',') {
        let flat = case.starts_with('f');
        let count: usize = case.trim_start_matches('f').parse().unwrap();
        assert!(matches!(count, 1000 | 10000 | 100000));
        for round in 1..=rounds {
            for &method in &order {
                let setup = Instant::now();
                populate(&path, count, flat);
                assert_eq!(path.canonicalize().unwrap(), path);
                let plan = match method {
                    "fast" | "permanent" => Some(
                        prepare_delete(
                            &Host,
                            &base,
                            std::slice::from_ref(&path),
                            if method == "fast" {
                                DeleteMode::Fast
                            } else {
                                DeleteMode::Permanent
                            },
                        )
                        .unwrap(),
                    ),
                    _ => None,
                };
                let setup_ms = setup.elapsed().as_millis();
                let start = Instant::now();
                match method {
                    "fast" | "permanent" => {
                        execute(
                            &Host,
                            Operation::Delete(plan.unwrap()),
                            &TaskControl::default(),
                            |_| unreachable!(),
                        )
                        .unwrap();
                    }
                    #[cfg(windows)]
                    "win32" => win32(&path),
                    "std" => fs::remove_dir_all(&path).unwrap(),
                    #[cfg(windows)]
                    "cmd" => {
                        // 固定字面量, 仅在本测试创建的独占临时目录中运行, 禁用 AutoRun
                        let cmd = std::path::PathBuf::from(env::var_os("SystemRoot").unwrap())
                            .join("System32")
                            .join("cmd.exe");
                        assert!(
                            Command::new(cmd)
                                .current_dir(temp.path())
                                .args(["/d", "/c", "rd", "/s", "/q", "tree"])
                                .status()
                                .unwrap()
                                .success()
                        );
                    }
                    "p2" | "p4" | "p8" => parallel(&path, method[1..].parse().unwrap()),
                    _ => panic!("unsupported method"),
                }
                let ms = start.elapsed().as_secs_f64() * 1000.;
                assert!(!path.try_exists().unwrap());
                assert_eq!(fs::read(&keep).unwrap(), b"keep");
                println!("RESULT,{case},{round},{method},{ms:.3},{setup_ms}");
            }
            let shift = order.len().div_ceil(3) % order.len();
            order.rotate_left(shift);
        }
    }
}
