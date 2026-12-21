#![cfg(target_os = "macos")]
// NSWorkspace 会初始化 AppKit, 独立进程运行以免与 PTY 测试的 fork/exec 并发
use objc2_foundation::{NSString, NSURL};
use std::{fs, path::Path};
use xfm_platform::{ExternalTarget, Platform};
use xfm_platform_macos::Mac;

#[test]
fn isolated_build_only_reads_folder_handler() {
    objc2::rc::autoreleasepool(|_| {
        let state = Mac.folder_handler(None).unwrap();
        assert!(state.app.is_absolute());
        assert!(!state.installed);
    });
}

#[test]
fn file_urls_are_decoded_once_and_never_executed() {
    objc2::rc::autoreleasepool(|_| {
        for url in [
            "https://example.org/",
            "file://server/test",
            "file:///tmp/%00",
            "file:relative",
        ] {
            assert!(Mac.external_target(url).is_err());
        }
        let temp = std::env::temp_dir().join(format!("xfm-url-{} #中文", std::process::id()));
        fs::create_dir(&temp).unwrap();
        let file = temp.join("a%20b");
        fs::write(&file, b"").unwrap();
        let url = |p: &Path, d| {
            NSURL::fileURLWithPath_isDirectory(&NSString::from_str(p.to_str().unwrap()), d)
                .absoluteString()
                .unwrap()
                .to_string()
        };
        assert_eq!(
            Mac.external_target(&url(&temp, true)).unwrap(),
            ExternalTarget::Folder(temp.clone())
        );
        assert_eq!(
            Mac.external_target(&url(&file, false)).unwrap(),
            ExternalTarget::Reveal(file.clone())
        );
        fs::remove_file(file).unwrap();
        fs::remove_dir(temp).unwrap();
    });
}
