use std::{
    fs::{self, File},
    io::Write,
    sync::{Arc, Mutex},
    time::Instant,
};

use tempfile::tempdir;
use xfm_filesystem::{Answer, Decision, Operation, TaskControl, execute};

#[cfg(target_os = "macos")]
use xfm_platform_macos::Mac as Host;
#[cfg(windows)]
use xfm_platform_windows::Windows as Host;

const SMALL: u64 = 2_000;
const LARGE_MIB: u64 = 256;

#[cfg(target_os = "macos")]
#[test]
fn mac_clone_preserves_source_and_checks_identity() {
    use xfm_platform::FileOps;
    let root = tempdir().unwrap();
    let src = root.path().join("源");
    let dst = root.path().join("副本");
    fs::write(&src, b"original").unwrap();
    let input = Host.open_source(&src).unwrap();
    let stamp = Host.inspect_open_file(&input).unwrap().stamp;
    let Some(mut batch) = Host.clone_batch(root.path(), stamp.id.0) else {
        return;
    };
    let mut wrong = stamp;
    wrong.id.1 ^= 1;
    assert!(batch.try_clone(&input, wrong, &dst).is_err());
    assert!(!dst.exists());
    assert!(batch.try_clone(&input, stamp, &dst).unwrap());
    batch.finish().unwrap();
    assert_ne!(Host.inspect(&dst).unwrap().stamp.id, stamp.id);
    assert_eq!(fs::read(&dst).unwrap(), b"original");
    fs::write(&dst, b"changed").unwrap();
    assert!(batch.try_clone(&input, stamp, &dst).is_err());
    assert_eq!(fs::read(&dst).unwrap(), b"changed");
    assert_eq!(fs::read(&src).unwrap(), b"original");
}

#[cfg(target_os = "macos")]
#[test]
fn mac_many_sources_verify_data_and_undo_across_batches() {
    let root = tempdir().unwrap();
    let parent = root.path().join("target");
    fs::create_dir(&parent).unwrap();
    let sources: Vec<_> = (0..513u32)
        .map(|i| {
            let path = root.path().join(i.to_string());
            fs::write(&path, i.to_le_bytes()).unwrap();
            path
        })
        .collect();
    let control = TaskControl::default();
    let report = execute(
        &Host,
        Operation::Copy {
            sources: sources.clone(),
            parent: parent.clone(),
        },
        &control,
        |_| Answer::once(Decision::Cancel),
    )
    .unwrap();
    assert_eq!(report.files, 513);
    assert_eq!(control.progress().processed_bytes, 513 * 4);
    assert_eq!(control.take_undo().items.len(), 513);
    for (i, path) in sources.iter().enumerate() {
        let data = (i as u32).to_le_bytes();
        assert_eq!(fs::read(path).unwrap(), data);
        assert_eq!(fs::read(parent.join(i.to_string())).unwrap(), data);
    }
}

#[test]
#[ignore = "Release benchmark with controlled local fixtures"]
fn small_files_large_file_and_cancel() {
    let root = tempdir().unwrap();
    let source = root.path().join("小文件目录");
    let target = root.path().join("目标目录");
    fs::create_dir(&source).unwrap();
    fs::create_dir(&target).unwrap();
    for index in 0..SMALL {
        fs::write(source.join(format!("{index:05}")), [42u8; 4096]).unwrap();
    }
    let start = Instant::now();
    let report = execute(
        &Host,
        Operation::Copy {
            sources: vec![source],
            parent: target.clone(),
        },
        &TaskControl::default(),
        |_| Answer::once(Decision::Cancel),
    )
    .unwrap();
    let elapsed = start.elapsed();
    assert_eq!(report.files, SMALL);
    assert_eq!(
        fs::read_dir(target.join("小文件目录")).unwrap().count() as u64,
        SMALL
    );
    println!(
        "XFM_OP small_files={SMALL} bytes={} millis={} peak_mib={:.2}",
        SMALL * 4096,
        elapsed.as_millis(),
        peak_mib()
    );

    let large = root.path().join("大文件.bin");
    let mut file = File::create_new(&large).unwrap();
    let bytes = vec![61u8; 1024 * 1024];
    for _ in 0..LARGE_MIB {
        file.write_all(&bytes).unwrap();
    }
    file.sync_all().unwrap();
    drop(file);
    let start = Instant::now();
    let report = execute(
        &Host,
        Operation::Copy {
            sources: vec![large.clone()],
            parent: target.clone(),
        },
        &TaskControl::default(),
        |_| Answer::once(Decision::Cancel),
    )
    .unwrap();
    let elapsed = start.elapsed();
    assert_eq!(report.files, 1);
    assert_eq!(
        fs::metadata(target.join("大文件.bin")).unwrap().len(),
        LARGE_MIB * 1024 * 1024
    );
    println!(
        "XFM_OP large_mib={LARGE_MIB} millis={} throughput_mib_s={:.2} peak_mib={:.2}",
        elapsed.as_millis(),
        LARGE_MIB as f64 / elapsed.as_secs_f64(),
        peak_mib()
    );

    let weak = Arc::new(Mutex::new(std::sync::Weak::<TaskControl>::new()));
    let callback = weak.clone();
    let when = Arc::new(Mutex::new(None::<Instant>));
    let cut = when.clone();
    let control = Arc::new(TaskControl::with_observer(move |progress| {
        if progress.processed_bytes >= 8 * 1024 * 1024 {
            cut.lock().unwrap().get_or_insert_with(Instant::now);
            callback.lock().unwrap().upgrade().unwrap().cancel();
        }
    }));
    *weak.lock().unwrap() = Arc::downgrade(&control);
    let cancel_target = root.path().join("取消验证");
    fs::create_dir(&cancel_target).unwrap();
    let err = execute(
        &Host,
        Operation::Copy {
            sources: vec![large.clone()],
            parent: cancel_target.clone(),
        },
        &control,
        |_| Answer::once(Decision::Cancel),
    )
    .unwrap_err();
    let stop = when.lock().unwrap().unwrap().elapsed();
    assert!(err.is_cancelled());
    assert!(fs::read_dir(cancel_target).unwrap().next().is_none());
    assert_eq!(fs::metadata(large).unwrap().len(), LARGE_MIB * 1024 * 1024);
    println!(
        "XFM_OP cancelled_bytes={} committed_files=0 cancellation_ms={} peak_mib={:.2}",
        control.progress().processed_bytes,
        stop.as_millis(),
        peak_mib()
    );
}

#[cfg(target_os = "macos")]
fn peak_mib() -> f64 {
    let mut usage = std::mem::MaybeUninit::<libc::rusage>::uninit();
    // getrusage 填充当前进程的统计结构,Darwin 的 ru_maxrss 以字节计.
    unsafe {
        assert_eq!(libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()), 0);
        usage.assume_init().ru_maxrss as f64 / 1_048_576.
    }
}

#[cfg(windows)]
fn peak_mib() -> f64 {
    use windows::Win32::System::{
        ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
        Threading::GetCurrentProcess,
    };
    let size = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    let mut counters = PROCESS_MEMORY_COUNTERS {
        cb: size,
        ..Default::default()
    };
    // 伪句柄指向当前测试进程,缓冲区大小与类型一致.
    unsafe {
        GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, size).unwrap();
    }
    counters.PeakWorkingSetSize as f64 / 1_048_576.
}

#[cfg(windows)]
#[test]
#[ignore = "Release multi-selection benchmark, including full verification outside the timer"]
fn multiselect_local_files() {
    local_copies(
        false,
        &[
            (1_000, 4096),
            (5_000, 4096),
            (1_000, 64 * 1024),
            (512, 1024 * 1024),
        ],
    );
}

#[cfg(windows)]
#[test]
#[ignore = "Release folder benchmark, including full verification outside the timer"]
fn folder_local_files() {
    local_copies(
        true,
        &[
            (1_000, 4096),
            (5_000, 4096),
            (1_000, 64 * 1024),
            (1_000, 256 * 1024),
            (1_000, 512 * 1024),
            (512, 1024 * 1024),
        ],
    );
}

#[cfg(windows)]
#[test]
#[ignore = "Release directory strategy boundaries with full verification"]
fn folder_strategy_boundaries() {
    local_copies(
        true,
        &[
            (1025, 65536),
            (1024, 65536),
            (1000, 131073),
            (1000, 131072),
            (1000, 65536),
            (1000, 4096),
        ],
    );
}

#[cfg(windows)]
fn local_copies(folder: bool, cases: &[(usize, usize)]) {
    use xfm_filesystem::UndoIssue;
    use xfm_platform::FileOps;
    for &(count, bytes) in cases {
        let root = tempdir().unwrap();
        let source = root.path().join("多选来源");
        let target = root.path().join("多选目标");
        fs::create_dir(&source).unwrap();
        fs::create_dir(&target).unwrap();
        let mut data = vec![0u8; bytes];
        let mut sources = if folder {
            vec![source.clone()]
        } else {
            Vec::with_capacity(count)
        };
        for i in 0..count {
            let path = source.join(format!("doc-{i}.bin"));
            data.fill(i as u8);
            data[..8].copy_from_slice(&(i as u64).to_le_bytes());
            fs::write(&path, &data).unwrap();
            if !folder {
                sources.push(path);
            }
        }
        let roots = sources.len();
        let eligible = Host.supports_cached_copy(&source)
            && Host.supports_cached_copy(&target)
            && Host.guard_copy_destination(&target).is_some();
        let control = TaskControl::default();
        let op = Operation::Copy {
            sources,
            parent: target.clone(),
        };
        let start = Instant::now();
        let report = execute(&Host, op, &control, |_| Answer::once(Decision::Cancel)).unwrap();
        let elapsed = start.elapsed();
        let peak = peak_mib();
        assert_eq!(report.files, count as u64);
        assert_eq!(control.progress().processed_bytes, (count * bytes) as u64);
        assert_eq!(control.progress().completed_roots, roots);
        let undo = control.take_undo();
        assert_eq!(undo.committed, roots);
        if roots == 5_000 {
            assert_eq!(undo.issue, Some(UndoIssue::Limit));
            assert!(undo.items.is_empty());
        } else {
            assert_eq!(undo.items.len(), roots);
        }
        let target = if folder {
            target.join(source.file_name().unwrap())
        } else {
            target
        };
        assert_eq!(fs::read_dir(&target).unwrap().count(), count);
        for i in 0..count {
            let name = format!("doc-{i}.bin");
            data.fill(i as u8);
            data[..8].copy_from_slice(&(i as u64).to_le_bytes());
            assert!(fs::read(source.join(&name)).unwrap() == data);
            assert!(fs::read(target.join(&name)).unwrap() == data);
        }
        println!(
            "XFM_OP selected={roots} files={count} bytes_per_file={bytes} eligible={eligible} millis={:.2} peak_mib={peak:.2}",
            elapsed.as_secs_f64() * 1000.
        );
    }
}
