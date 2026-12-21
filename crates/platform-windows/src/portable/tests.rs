use super::*;
use crate::Windows;
use xfm_platform::Platform;

const Y700: &str = r"\\?\usb#vid_17ef&pid_1abc&mi_00#demo#{6ac27878-a6fa-4155-ba85-f98f491d4f33}";
const COMPUTER: &str = r"::{20D04FE0-3AEA-1069-A2D8-08002B30309D}\";

#[test]
fn wpd_and_shell_match_by_identity_not_friendly_name() {
    let key = device_id(Y700).unwrap();
    assert_eq!(
        shell_id(&format!("{COMPUTER}{}", Y700.to_uppercase())),
        Some(key.clone())
    );
    assert_eq!(shell_id(&format!(r"{Y700}\")), Some(key.clone()));
    assert_ne!(shell_id(&Y700.replace("demo", "other")), Some(key));
    assert_eq!(
        label(" 拯救者平板 Y700 ").as_deref(),
        Some("拯救者平板 Y700")
    );
    assert_eq!(label(Y700), None);
    assert_eq!(label(&format!("{COMPUTER}{Y700}")), None);
    assert_eq!(label("\r\n"), None);
}

#[test]
fn object_operations_fail_closed_before_contacting_real_hardware() {
    let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let alt = Y700.replace("demo", "other");
    let entry = xfm_platform::PortableEntry {
        id: object::encode(Y700, "sid", "persistent"),
        name: "IMG001.jpg".into(),
        available: true,
        bytes: Some(8),
        modified: None,
        folder: false,
        free: None,
        capacity: None,
    };
    let list = |key, token| {
        Windows
            .portable_children(key, token, cancel.clone())
            .unwrap_err()
            .kind()
    };
    assert_eq!(list(r"C:\", None), io::ErrorKind::InvalidInput);
    assert_eq!(list(Y700, Some(r"C:\Temp")), io::ErrorKind::InvalidInput);
    assert_eq!(list(&alt, Some(&entry.id)), io::ErrorKind::InvalidInput);
    assert_eq!(list(Y700, Some(&entry.id)), io::ErrorKind::Interrupted);
    assert_eq!(list(Y700, None), io::ErrorKind::Interrupted);
    for write in [false, true] {
        assert_eq!(
            transfer(
                Y700,
                write,
                cancel.clone(),
                &mut |_| panic!("cancelled"),
                false
            )
            .unwrap_err()
            .kind(),
            io::ErrorKind::Interrupted
        );
    }
}

#[test]
fn deadline_and_mid_request_cancellation_discard_the_result() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    let cancel = Arc::new(AtomicBool::new(false));
    let before = worker::run(Some(cancel.clone()), Duration::ZERO, |_| Ok(1));
    assert_eq!(before.unwrap_err().kind(), io::ErrorKind::TimedOut);
    let cancelled = worker::run(Some(cancel.clone()), Duration::from_secs(5), move |_| {
        cancel.store(true, Ordering::Relaxed);
        Ok(1)
    });
    assert_eq!(cancelled.unwrap_err().kind(), io::ErrorKind::Interrupted);
}

#[test]
fn rejects_drives_shortcuts_unrelated_namespaces_and_storage_descendants() {
    for input in [
        r"C:\Windows",
        r"\\host\share",
        r"::{00000000-0000-0000-0000-000000000000}",
        r"shell:AppsFolder",
        "https://example.com",
        r"cmd.exe /c echo",
        r"X:\Shortcut.lnk",
        &Y700.replace("6ac27878", "00000000"),
        &Y700.replace("usb#vid_17ef", "SWD#WPDBUSENUM#_??_USBSTOR#disk"),
        &Y700.replace("usb#vid_17ef", "storage#volume"),
        &Y700.replace("demo", "a\0b"),
        &format!(r"{Y700}\SID-123"),
        &format!(r"{Y700}\..\other"),
        &format!("{Y700}\" /select,"),
        &format!(r"::{{DEADBEEF-3AEA-1069-A2D8-08002B30309D}}\{Y700}"),
    ] {
        assert!(shell_id(input).is_none());
        assert_eq!(
            Windows.open_portable_device(input).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }
}

#[test]
fn no_wpd_devices_needs_no_shell_discovery() {
    // 不初始化 COM 即可处理空集
    assert!(shell_items(&BTreeMap::new()).unwrap().is_empty());
}

#[test]
fn waiting_usb_device_keeps_its_name_without_exposing_volume_aliases_or_ambiguous_ids() {
    let alias = Y700.replace(
        "usb#vid_17ef&pid_1abc&mi_00#demo",
        "swd#wpdbusenum#{demo}#0000000000100000",
    );
    let connected = BTreeMap::from([
        (Y700.to_owned(), Some("拯救者平板 Y700".to_owned())),
        (alias.clone(), Some("U盘".to_owned())),
    ]);
    let entries = project(connected.clone(), Ok(BTreeMap::new())).unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].name, "拯救者平板 Y700");
    assert_eq!(
        entries,
        project(connected.clone(), Err(io::ErrorKind::TimedOut.into())).unwrap()
    );
    assert!(
        project(connected, Ok(BTreeMap::from([(Y700.to_owned(), None)])))
            .unwrap()
            .is_empty()
    );
    assert!(
        project(
            BTreeMap::from([(alias, None)]),
            Err(io::ErrorKind::TimedOut.into())
        )
        .is_err()
    );
}

#[test]
#[ignore = "需要本机 WPD 与 Explorer 组件, 仅读取设备列表, 不打开任何设备"]
fn installed_wpd_and_this_pc_are_queryable() {
    let now = std::time::Instant::now();
    let devices = Windows.portable_devices().unwrap();
    println!(
        "portable device count {}, elapsed {:?}",
        devices.len(),
        now.elapsed()
    );
    assert!(
        devices
            .iter()
            .all(|device| device_id(&device.id).is_some() && !device.name.is_empty())
    );
    sta(|| {
        let never_present = Y700.replace("demo", "xfm-test-unconnected-wpd-id");
        let candidates = BTreeMap::from([(never_present, None)]);
        assert!(shell_items(&candidates)?.is_empty());
        Ok(())
    })
    .unwrap();
}
