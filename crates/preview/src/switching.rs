use super::*;
use std::{
    path::Path,
    time::{Duration, Instant},
};
use xfm_core::{Entry, Kind};
use xfm_platform::{Platform, PreviewAccess};
struct Slow(async_channel::Sender<()>, async_channel::Receiver<()>);
impl Platform for Slow {
    fn places(&self) -> Vec<xfm_platform::Place> {
        unreachable!()
    }
    fn open(&self, _: &Path) -> std::io::Result<()> {
        unreachable!()
    }
    fn is_hidden(&self, _: &Path, _: Option<&std::fs::Metadata>) -> bool {
        unreachable!()
    }
    fn preview_access(&self, _: &Path) -> PreviewAccess {
        self.0.send_blocking(()).unwrap();
        self.1.recv_blocking().unwrap();
        PreviewAccess::Unavailable
    }
}
fn item() -> Entry {
    Entry {
        kind: Kind::File,
        path: "slow.txt".into(),
        name: "slow.txt".into(),
        extension: Some("txt".into()),
        symlink: false,
        hidden: false,
        size: None,
        modified: None,
        details: Default::default(),
    }
}

#[test]
fn switch_while_previous_read_is_stalled() {
    let (started, ready) = async_channel::bounded(1);
    let (release, wait) = async_channel::bounded(1);
    let provider = Provider::start(Arc::new(Slow(started, wait)), Arc::new).unwrap();
    let old = provider.request(item(), 1024, None, false);
    ready.recv_blocking().unwrap();
    drop(old);
    let mut elapsed = Vec::new();
    let limit = Duration::from_millis(600);
    let (done, timeout) = std::sync::mpsc::channel::<()>();
    let stalled = std::thread::spawn(move || {
        let slow = timeout.recv_timeout(limit).is_err();
        release.send_blocking(()).unwrap();
        slow
    });
    for _ in 0..5 {
        let begin = Instant::now();
        let new = provider.request(
            item(),
            1024,
            Some(StationSource::Clipboard(Arc::from(&b"ok"[..]))),
            false,
        );
        let Output::Document(d, None) = new.recv_blocking().unwrap() else {
            panic!()
        };
        assert_eq!(d.text(false).body, "ok");
        elapsed.push(begin.elapsed().as_micros());
    }
    let _ = done.send(());
    let delayed = stalled.join().unwrap();
    eprintln!("XFM_PREVIEW blocked_switch_us={elapsed:?} timed_out={delayed}");
    assert!(!delayed, "新预览不应等待旧请求解除阻塞");
}

#[test]
fn failed_read_is_reported_before_optional_shell_icon_returns() {
    struct StalledIcon(async_channel::Sender<()>, async_channel::Receiver<()>);
    impl Platform for StalledIcon {
        fn places(&self) -> Vec<xfm_platform::Place> {
            unreachable!()
        }
        fn open(&self, _: &Path) -> std::io::Result<()> {
            unreachable!()
        }
        fn is_hidden(&self, _: &Path, _: Option<&std::fs::Metadata>) -> bool {
            unreachable!()
        }
        fn preview_access(&self, _: &Path) -> PreviewAccess {
            PreviewAccess::Local
        }
        fn file_icon(&self, _: &xfm_platform::FileIconKind) -> Option<xfm_platform::FileIcon> {
            self.0.send_blocking(()).unwrap();
            self.1.recv_blocking().ok()?;
            Some(xfm_platform::FileIcon {
                size: 1,
                bgra: vec![0, 0, 0, 255],
            })
        }
    }
    let (started, ready) = async_channel::bounded(1);
    let (release, wait) = async_channel::bounded(1);
    let provider = Provider::start(Arc::new(StalledIcon(started, wait)), Arc::new).unwrap();
    let entry = Entry {
        path: "未标题-4.png".into(),
        name: "未标题-4.png".into(),
        extension: Some("png".into()),
        ..item()
    };
    // 没有 FileOps 的测试平台模拟文件无法读取, 不接触真实文件
    let output = provider.request(entry, 1024, None, false);
    ready.recv_blocking().unwrap();
    assert!(matches!(output.try_recv(),Ok(Output::Info(None,reason)) if !reason.is_empty()));
    release.send_blocking(()).unwrap();
    assert!(matches!(
        output.recv_blocking(),
        Ok(Output::Info(Some(_), _))
    ));
}
