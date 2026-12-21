use super::*;
use std::cell::RefCell;
use xfm_platform_windows::Windows;

fn item(name: &str, size: Option<u64>) -> PortableEntry {
    PortableEntry {
        id: name.into(),
        name: name.into(),
        folder: size.is_none(),
        bytes: size,
        available: true,
        modified: None,
        capacity: None,
        free: None,
    }
}

#[test]
fn staged_device_move_requires_intact_destination_and_keeps_namesakes() {
    for corrupt in [true, false] {
        let host = Host {
            corrupt,
            ..Default::default()
        };
        let mut original = item("one.txt", Some(3));
        original.id = "original".into();
        host.objects.lock().unwrap().extend([
            ("src".into(), original.clone(), b"abc".to_vec()),
            ("dst".into(), item("one.txt", Some(3)), b"xyz".to_vec()),
        ]);
        let job = PortableCopy::Manage {
            device: "left".into(),
            action: DeviceAction::Between {
                from: "src".into(),
                items: vec![original],
                target: "right".into(),
                parent: "dst".into(),
                moving: true,
                native: false,
            },
        };
        let result = run(&host, job, &TaskControl::default());
        assert_eq!(result.is_ok(), !corrupt, "{result:?}");
        assert_eq!(host.children("src").unwrap().len(), usize::from(corrupt));
        let items = host.objects.lock().unwrap();
        assert!(
            items
                .iter()
                .any(|(p, e, data)| p == "dst" && e.name == "one.txt" && data == b"xyz")
        );
        if !corrupt {
            assert!(
                items
                    .iter()
                    .any(|(p, e, data)| p == "dst" && e.name == "one (2).txt" && data == b"abc")
            );
        }
    }
}
#[derive(Default)]
struct Fake {
    sent: RefCell<Vec<(String, String, u64)>>,
    short: bool,
    stop: Option<std::sync::Arc<TaskControl>>,
}
impl PortableIo for Fake {
    fn children(&self, parent: &str) -> io::Result<Vec<PortableEntry>> {
        Ok(match parent {
            "nested" => vec![item("例.txt", Some(5)), item("empty", Some(0))],
            "root" => vec![item("large.bin", Some(1))],
            "cycle" => vec![item("cycle", None)],
            _ => vec![],
        })
    }
    fn create_folder(&self, _: &str, name: &str) -> io::Result<String> {
        Ok(name.into())
    }
    fn download(&self, entry: &PortableEntry, sink: &mut (dyn Write + Send)) -> io::Result<()> {
        let buf = vec![0xab; 65537];
        let mut left = entry.bytes.unwrap();
        while left > 0 {
            let n = left.min(buf.len() as u64);
            sink.write_all(&buf[..n as usize])?;
            left -= n;
            if self.short {
                break;
            }
            if let Some(stop) = &self.stop {
                stop.cancel()
            }
        }
        Ok(())
    }
    fn upload(&self, parent: &str, name: &str, size: u64, source: &mut dyn Read) -> io::Result<()> {
        let mut data = vec![0; 131071];
        let mut total = 0;
        loop {
            let n = source.read(&mut data)?;
            if n == 0 {
                break;
            }
            assert!(data[..n].iter().all(|b| *b == 0xab));
            total += n as u64;
        }
        assert_eq!(size, total);
        self.sent
            .borrow_mut()
            .push((parent.into(), name.into(), size));
        Ok(())
    }
}
fn download(parent: &Path, items: Vec<PortableEntry>) -> PortableCopy {
    PortableCopy::Download {
        device: "test".into(),
        parent: parent.into(),
        items,
    }
}
#[test]
fn large_stream_round_trip_nested_empty_and_name_conflicts() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let n = 129 * 1024 * 1024 + 3;
    let dev = Fake::default();
    let task = TaskControl::default();
    let op = download(dir, vec![item("large.bin", Some(n)), item("nested", None)]);
    let r = copy(&Windows, &dev, &task, &op).unwrap();
    assert_eq!((r.files, r.directories), (3, 1));
    assert_eq!(task.progress().processed_bytes, n + 5);
    assert_eq!(task.progress().completed_roots, 2);
    let undo = task.take_undo();
    assert_eq!(undo.items.len(), 2, "{undo:?}");
    let send = PortableCopy::Upload {
        lease: None,
        device: "test".into(),
        parent: "root".into(),
        sources: vec![dir.join("large.bin"), dir.join("nested")],
    };
    let up = TaskControl::default();
    copy(&Windows, &dev, &up, &send).unwrap();
    assert_eq!(up.progress().processed_bytes, n + 5);
    assert!(
        dev.sent
            .borrow()
            .contains(&("root".into(), "large (2).bin".into(), n))
    );
    assert!(
        dev.sent
            .borrow()
            .contains(&("nested".into(), "empty".into(), 0))
    );
    let dup = download(dir, vec![item("large.bin", Some(7))]);
    copy(&Windows, &dev, &TaskControl::default(), &dup).unwrap();
    assert_eq!(fs::metadata(dir.join("large.bin")).unwrap().len(), n);
    assert_eq!(fs::read(dir.join("large (2).bin")).unwrap(), vec![0xab; 7]);
}

#[test]
fn device_directory_with_unrelated_child_has_no_undo() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let tmp = tempfile::tempdir().unwrap();
    let foreign = tmp.path().join("nested/external.txt");
    let inject = foreign.clone();
    let injected = AtomicBool::new(false);
    let task = TaskControl::with_observer(move |p| {
        if p.processed_files == 1 && !injected.swap(true, Ordering::Relaxed) {
            fs::write(&inject, b"foreign").unwrap();
        }
    });
    let op = download(tmp.path(), vec![item("nested", None)]);
    let report = copy(&Windows, &Fake::default(), &task, &op).unwrap();
    assert_eq!(report.files, 2);
    let batch = task.take_undo();
    assert_eq!(batch.issue, Some(UndoIssue::Unverified));
    assert_eq!((batch.committed, batch.captured), (1, 0));
    assert!(batch.items.is_empty());
    assert_eq!(fs::read(foreign).unwrap(), b"foreign");
}
#[test]
fn interrupted_or_short_stream_never_publishes_and_names_cannot_escape() {
    let dir = tempfile::tempdir().unwrap();
    let op = download(dir.path(), vec![item("x.bin", Some(1024 * 1024))]);
    for short in [true, false] {
        let control = std::sync::Arc::new(TaskControl::default());
        let dev = Fake {
            short,
            stop: Some(control.clone()),
            ..Default::default()
        };
        assert!(copy(&Windows, &dev, &control, &op).is_err());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }
    for name in ["..", "../bad", "a:b", "C:\\abs", "NUL", "folder\\bad"] {
        assert!(unique(name, false, |_| Ok(false)).is_err());
    }
    assert!(
        copy(
            &Windows,
            &Fake::default(),
            &TaskControl::default(),
            &download(dir.path(), vec![item("cycle", None)])
        )
        .is_err()
    );
}
#[test]
fn virtual_copy_uses_queue_without_overwriting_existing_files() {
    use std::sync::Arc;
    let dir = tempfile::tempdir().unwrap();
    let existing = dir.path().join("照片.jpg");
    fs::write(&existing, b"safe").unwrap();
    let files = Arc::new(crate::virtual_file::MemoryExport(vec![
        ("照片.jpg".into(), Arc::from(&b"original"[..])),
        ("空.txt".into(), Arc::from([])),
    ]));
    let job = PortableCopy::virtual_files(files, dir.path().to_owned());
    let progress = TaskControl::default();
    run(&Windows, job, &progress).unwrap();
    assert_eq!(progress.progress().completed_roots, 2);
    assert_eq!(fs::read(existing).unwrap(), b"safe");
    assert_eq!(
        fs::read(dir.path().join("照片 (2).jpg")).unwrap(),
        b"original"
    );
    assert_eq!(fs::metadata(dir.path().join("空.txt")).unwrap().len(), 0);
}
#[test]
fn portable_retry_excludes_completed_roots() {
    let mut job = download(
        Path::new("unused"),
        vec![item("1", Some(1)), item("2", Some(2))],
    );
    job.remaining(1);
    assert!(matches!(job,PortableCopy::Download{items,..} if items==[item("2",Some(2))]));
}

#[derive(Default)]
struct Host {
    objects: std::sync::Mutex<Vec<(String, PortableEntry, Vec<u8>)>>,
    recycled: std::sync::Mutex<Vec<PathBuf>>,
    corrupt: bool,
}
impl FileOps for Host {
    fn portable_session(
        &self,
        _: &str,
        _: bool,
        _: std::sync::Arc<std::sync::atomic::AtomicBool>,
        run: &mut (dyn FnMut(&dyn PortableIo) + Send),
    ) -> io::Result<()> {
        run(self);
        Ok(())
    }
    fn inspect(&self, p: &Path) -> io::Result<xfm_platform::InspectedFile> {
        Windows.inspect(p)
    }
    fn open_source(&self, p: &Path) -> io::Result<fs::File> {
        Windows.open_source(p)
    }
    fn inspect_open_file(&self, f: &fs::File) -> io::Result<xfm_platform::InspectedFile> {
        Windows.inspect_open_file(f)
    }
    fn rename_exclusive(&self, _: &Path, _: &Path) -> io::Result<()> {
        unreachable!()
    }
    fn create_link(&self, _: &Path, _: &Path, _: xfm_platform::LinkKind) -> io::Result<()> {
        unreachable!()
    }
    fn check_move_attributes(&self, path: &Path) -> io::Result<()> {
        Windows.check_move_attributes(path)
    }
    fn recycle(&self, path: &Path) -> io::Result<()> {
        self.recycled.lock().unwrap().push(path.to_owned());
        Ok(())
    }
}
impl PortableIo for Host {
    fn children(&self, parent: &str) -> io::Result<Vec<PortableEntry>> {
        Ok(self
            .objects
            .lock()
            .unwrap()
            .iter()
            .filter(|(p, _, _)| p == parent)
            .map(|(_, e, _)| e.clone())
            .collect())
    }
    fn create_folder(&self, parent: &str, name: &str) -> io::Result<String> {
        self.objects
            .lock()
            .unwrap()
            .push((parent.into(), item(name, None), vec![]));
        Ok(name.into())
    }
    fn upload(&self, parent: &str, name: &str, size: u64, source: &mut dyn Read) -> io::Result<()> {
        let mut data = Vec::new();
        source.read_to_end(&mut data)?;
        if self.corrupt && !data.is_empty() {
            data[0] ^= 1
        }
        self.objects
            .lock()
            .unwrap()
            .push((parent.into(), item(name, Some(size)), data));
        Ok(())
    }
    fn download(&self, e: &PortableEntry, sink: &mut (dyn Write + Send)) -> io::Result<()> {
        let items = self.objects.lock().unwrap();
        let (_, _, data) = items
            .iter()
            .find(|(_, entry, _)| entry == e)
            .ok_or(io::ErrorKind::NotFound)?;
        sink.write_all(data)
    }
    fn remove_one(&self, parent: &str, item: &PortableEntry) -> io::Result<()> {
        let mut entries = self.objects.lock().unwrap();
        assert!(!entries.iter().any(|(p, _, _)| p == &item.id));
        let i = entries
            .iter()
            .position(|(p, e, _)| e == item && p == parent)
            .ok_or(io::ErrorKind::NotFound)?;
        entries.remove(i);
        Ok(())
    }
}
#[test]
fn verified_cut_round_trips_directory_and_stops_on_same_length_corruption() {
    use DeviceAction::*;
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("nested");
    fs::create_dir(&path).unwrap();
    fs::write(path.join("file.txt"), b"same length").unwrap();
    for corrupt in [true, false] {
        let host = Host {
            corrupt,
            ..Default::default()
        };
        let exec = |action| {
            run(
                &host,
                PortableCopy::Manage {
                    device: "dev".into(),
                    action,
                },
                &TaskControl::default(),
            )
        };
        let result = exec(Push {
            parent: "root".into(),
            sources: vec![path.clone()],
        });
        assert_eq!(result.is_ok(), !corrupt, "{result:?}");
        assert_eq!(host.recycled.lock().unwrap().len(), usize::from(!corrupt));
        if corrupt {
            continue;
        }
        let out = tempfile::tempdir().unwrap();
        exec(Pull {
            from: "root".into(),
            items: host.children("root").unwrap(),
            parent: out.path().into(),
        })
        .unwrap();
        assert_eq!(
            fs::read(out.path().join("nested/file.txt")).unwrap(),
            b"same length"
        );
        assert!(host.objects.lock().unwrap().is_empty())
    }
}
#[test]
fn stale_device_delete_and_cancel_keep_the_original() {
    let host = Host::default();
    host.create_folder("root", "keep").unwrap();
    let control = TaskControl::default();
    for parent in ["wrong", "root"] {
        if parent == "root" {
            control.cancel()
        }
        let job = PortableCopy::Manage {
            device: "dev".into(),
            action: DeviceAction::Delete {
                parent: parent.into(),
                items: vec![item("keep", None)],
            },
        };
        assert!(run(&host, job, &control).is_err());
        assert_eq!(host.children("root").unwrap().len(), 1);
    }
}
