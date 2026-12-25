use super::*;
use object::{
    Change, Connection,
    batch::{Meter, Plan},
};
use xfm_core::FtpOptions;

#[test]
fn ftp_never_bypasses_protocol_selection_or_read_only_policy() {
    let opts = FtpOptions::default();
    for address in [
        "ftp://host",
        "ftps://name:secret@host/",
        "ftps://host/path%0d%0a",
        "ftps://host/a%2Fb",
        "ftps://host:0/",
        "https://host",
        "ftps://host//x",
        "ftps://host/?arg",
    ] {
        assert!(
            Location::ftp(address, "", String::new(), opts).is_err(),
            "{address}"
        );
    }
    assert!(Location::parse("ftp://host", "", String::new()).is_err());
    let root = Location::ftp("ftps://host/folder/", "u", "test".into(), opts).unwrap();
    let c = Connection::named_files(root.clone(), "lab", true).unwrap();
    assert!(c.profile().read_only && c.profile().remembered);
    assert!(!c.access("").can_write() && !c.access("dir/").can_delete());
    assert!(c.check_permissions("").is_err());
    assert!(
        Plan::prepare(
            c.clone(),
            String::new(),
            vec![Change::Folder("new".into())],
            None,
            &Meter::default()
        )
        .is_err()
    );
    let mut reader = Client::new(&root);
    let p = Progress::default();
    assert!(reader.remove("sample", "v", &p).is_err());
    assert!(reader.rename("sample", "renamed", "v", &p).is_err());
    assert!(reader.mkdir("d/", &p).is_err());
    assert!(
        reader
            .put(
                Upload {
                    temp: "f",
                    target: "target",
                    replace: None
                },
                tempfile::tempfile().unwrap(),
                0,
                &p
            )
            .is_err()
    );
    let unencrypted = Location::ftp(
        "ftp://host/",
        "u",
        "test".into(),
        FtpOptions {
            security: FtpSecurity::Plain,
            active: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(Connection::named_files(unencrypted, "lab", true).is_err());
    p.cancel();
    assert_eq!(
        c.list("", &p).unwrap_err().kind(),
        io::ErrorKind::Interrupted
    );
}

#[test]
fn writes_are_opt_in_and_curl_keeps_login_off_command_line() {
    let old: FtpOptions =
        serde_json::from_str(r#"{"security":"ExplicitTls","active":false}"#).unwrap();
    assert!(!old.writable);
    let cfg = FtpOptions {
        writable: true,
        ..old
    };
    let root = Location::ftp("ftps://host/", "user-test", "pass-test".into(), cfg).unwrap();
    let connection = Connection::files(root.clone()).unwrap();
    assert!(!connection.profile().read_only && connection.access("").can_write());
    let cmd = command(&root, Request::Upload).unwrap();
    let args = cmd
        .get_args()
        .map(|s| s.to_str().unwrap())
        .collect::<Vec<_>>();
    assert!(args.contains(&"--ssl-reqd"));
    assert!(args.windows(2).any(|w| w == ["--upload-file", "-"]));
    assert!(
        !args
            .iter()
            .any(|s| s.contains("user-test") || s.contains("pass-test") || *s == "--config")
    );
    let p = Progress::default();
    p.cancel();
    let mut client = Client::new(&root);
    assert_eq!(
        client.mkdir("test/", &p).unwrap_err().kind(),
        io::ErrorKind::Interrupted
    );
    assert!(client.publish("missing", "file", Some("tag"), &p).is_err());
}

#[test]
fn ftp_system_curl_is_restricted_to_the_chosen_protocol_and_data_mode() {
    for (security, scheme, wire) in [
        (FtpSecurity::ExplicitTls, "ftps", "ftp"),
        (FtpSecurity::ImplicitTls, "ftps", "ftps"),
        (FtpSecurity::Plain, "ftp", "ftp"),
    ] {
        for active in [false, true] {
            let root = Location::ftp(
                &format!("{scheme}://host:2121/path/"),
                "test-user",
                "private-test".into(),
                FtpOptions {
                    security,
                    active,
                    ..Default::default()
                },
            )
            .unwrap();
            let child = object::files::resolve(&root, "a b/中;type=a").unwrap();
            let cmd = command(&child, Request::File(3)).unwrap();
            let args = cmd
                .get_args()
                .map(|v| v.to_str().unwrap())
                .collect::<Vec<_>>();
            assert_eq!(args[0], "-q");
            assert_eq!(args.contains(&"--ssl-reqd"), security != FtpSecurity::Plain);
            assert_eq!(args.contains(&"--ftp-skip-pasv-ip"), !active);
            assert_eq!(args.windows(2).any(|v| v == ["--ftp-port", "-"]), active);
            assert!(!args.contains(&"--insecure"));
            assert!(
                !args
                    .iter()
                    .any(|s| s.contains("private-test") || s.contains("test-user"))
            );
            assert_eq!(
                *args.last().unwrap(),
                format!("{wire}://host:2121/path/a%20b/%E4%B8%AD%3Btype=a")
            );
        }
    }
}

#[test]
fn ftp_listing_validates_names_facts_and_versions() {
    let p = Progress::default();
    let rows=listing::parse("type=cdir; .\r\ntype=pdir; ..\r\nType=Dir; 子目录\r\ntype=file;size=0;modify=20260302124510.012;  a #.txt\r\ntype=OS.unix=slink; link\r\n",true,&p).unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows[0].folder);
    assert_eq!(rows[1].name, " a #.txt");
    assert_eq!(rows[1].bytes, Some(0));
    let other = listing::parse(
        "type=file;size=0;modify=20260302124510.013;  a #.txt",
        true,
        &p,
    )
    .unwrap();
    assert_ne!(rows[1].version, other[0].version);
    for invalid in [
        "type=file; a/b",
        "type=file; ../f",
        "type=file; bad\\file",
        "type=dir; a\ntype=file; a",
        "type=file;size=x; a",
        "type=file;type=dir; b",
        "type=file;size=2; bad\0name",
    ] {
        assert!(listing::parse(invalid, true, &p).is_err());
    }
    let old=listing::parse("total 3\ndrwxr-xr-x 1 u grp 0 Jan 01 10:22 目录\n-rw-r--r-- 1 u grp 10 Feb 12 2026 a b.txt\nlrwxrwxrwx 1 u grp 0 Feb 12 2026 link -> other\n12-12-26  10:12AM       <DIR>          files\n12-12-26  10:12AM          11  b.txt",false,&p).unwrap();
    assert_eq!(old.len(), 4);
    assert!(old[0].folder && old[2].folder);
    assert_eq!(old[1].name, "a b.txt");
    assert_eq!(old[3].bytes, Some(11));
}

#[test]
fn unix_mode_and_ftp_operations_are_separate() {
    let mut access = None;
    let p = Progress::default();
    let rows=listing::directory("type=cdir;perm=elm; .\ntype=file;size=3;UNIX.mode=0644;perm=r; read\ntype=dir;UNIX.mode=040755;perm=ecdfm; dir\ntype=file;size=3;perm=wd; no_mode",true,&p,true,&mut access).unwrap();
    let access = object::Access::Ftp(access.unwrap());
    assert!(!access.can_write() && access.can_create());
    assert_eq!(rows[0].rights.mode, Some(0o644));
    assert!(!rows[0].rights.deletable() && !rows[0].rights.renamable());
    assert_eq!(rows[1].rights.mode, Some(0o755));
    assert!(rows[1].rights.deletable() && rows[1].rights.renamable());
    assert_eq!(rows[2].rights.mode, None);
    let rows = listing::parse(
        "-rwsr-Sr-t 1 owner g 2 Dec 24 10:00 app\n12-12-26  09:00AM  <DIR> files",
        false,
        &p,
    )
    .unwrap();
    assert_eq!(rows[0].rights.mode, Some(0o7745));
    assert_eq!(rows[1].rights.mode, None);
}
