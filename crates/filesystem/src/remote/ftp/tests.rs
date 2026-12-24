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
    let mut reader = Reader(&root);
    let p = Progress::default();
    assert!(reader.remove("sample", "v", &p).is_err());
    assert!(reader.rename("sample", "renamed", "v", &p).is_err());
    assert!(reader.mkdir("d/", &p).is_err());
    assert!(
        reader
            .put("f", tempfile::tempfile().unwrap(), 0, &p)
            .is_err()
    );
    let unencrypted = Location::ftp(
        "ftp://host/",
        "u",
        "test".into(),
        FtpOptions {
            security: FtpSecurity::Plain,
            active: true,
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
                FtpOptions { security, active },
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
