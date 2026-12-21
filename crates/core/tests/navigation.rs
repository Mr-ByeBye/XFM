use std::path::PathBuf;

use xfm_core::{Intent, Navigation};

#[test]
fn failed_restored_directory_recovers_once_without_invalid_history() {
    let home = std::path::PathBuf::from("home");
    let missing = home.join("disconnected-drive");
    let mut nav = Navigation::restored(missing, home.clone());
    let request = nav.begin(Intent::Refresh).unwrap();
    assert!(nav.complete(request.id, false));
    assert!(nav.recover_restored(&request.path));
    assert_eq!(nav.path(), home);
    assert!(!nav.can_back());
    assert!(!nav.recover_restored(&home));
}

#[test]
fn navigation_commits_only_after_a_successful_read() {
    let mut nav = Navigation::new(PathBuf::from("first"));
    let next = nav.begin(Intent::Open("second".into())).unwrap();
    assert_eq!(nav.path().to_str(), Some("first"));
    assert!(nav.complete(next.id, true));
    assert_eq!(nav.path().to_str(), Some("second"));
    let back = nav.begin(Intent::Back).unwrap();
    assert!(nav.complete(back.id, true));
    assert_eq!(nav.path().to_str(), Some("first"));
    assert!(nav.can_forward());
    let bad = nav.begin(Intent::Open("unreadable".into())).unwrap();
    assert!(nav.complete(bad.id, false));
    assert_eq!(nav.path().to_str(), Some("first"));
    assert!(nav.can_forward());
}

#[test]
fn late_result_cannot_replace_newer_directory() {
    let mut nav = Navigation::new("home".into());
    let slow = nav.begin(Intent::Open("slow".into())).unwrap();
    let fast = nav.begin(Intent::Open("fast".into())).unwrap();
    assert!(!nav.is_current(slow.id));
    assert!(!nav.complete(slow.id, true));
    assert!(nav.complete(fast.id, true));
    assert_eq!(nav.path().to_str(), Some("fast"));
    assert!(!nav.complete(slow.id, false));
}

#[test]
fn new_navigation_truncates_the_forward_history_after_back() {
    let mut nav = Navigation::new("home".into());
    for intent in [
        Intent::Open("old".into()),
        Intent::Back,
        Intent::Open("new".into()),
    ] {
        let read = nav.begin(intent).unwrap();
        assert!(nav.complete(read.id, true));
    }
    assert!(!nav.can_forward());
    assert_eq!(nav.path().to_str(), Some("new"));
}

#[test]
fn restarting_pending_work_keeps_the_target_intent() {
    let mut nav = Navigation::new("home".into());
    let first = nav.begin(Intent::Open("target".into())).unwrap();
    let second = nav.restart_pending().unwrap();
    assert_ne!(first.id, second.id);
    assert_eq!(first.path, second.path);
    assert!(nav.complete(second.id, true));
    assert_eq!(nav.path().to_str(), Some("target"));
}
