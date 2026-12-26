use super::*;
use std::io::Cursor;
use xfm_platform::{FileId, ObjectKind};

fn stamp(len: usize, id: u64) -> FileStamp {
    FileStamp {
        id: FileId(7, id),
        kind: ObjectKind::File,
        bytes: len as u64,
        modified: None,
        changed: 0,
        attributes: 0,
    }
}
fn open(data: &[u8]) -> Session {
    Session::start(&mut Cursor::new(data), stamp(data.len(), 1), None).unwrap()
}
fn page(s: &mut Session, b: &[u8], action: Action) -> Slice {
    let Update::Show(slice, _) = s
        .request(
            &mut Cursor::new(b),
            stamp(b.len(), 1),
            "log",
            action,
            || false,
        )
        .unwrap()
    else {
        panic!()
    };
    slice
}

#[test]
fn initial_read_is_bounded_and_scans_cancel_at_block_boundaries() {
    let b = "测试 abc def\r\n".repeat(200_000);
    let mut s = open(b.as_bytes());
    let view = page(&mut s, b.as_bytes(), Action::Around(0));
    assert!(!view.last && view.start == 0);
    assert!(view.doc.text(false).body.len() <= SIDE);
    assert!(s.index.tip().raw <= BLOCK as u64);
    let mut file = Cursor::new(b.as_bytes());
    let calls = std::cell::Cell::new(0);
    assert!(
        s.request(&mut file, stamp(b.len(), 1), "txt", Action::End, || {
            calls.set(calls.get() + 1);
            calls.get() > 3
        })
        .is_err()
    );
    assert!(s.index.tip().raw <= 4 * BLOCK as u64);
    let view = page(&mut s, b.as_bytes(), Action::Line(197_000));
    let t = view.doc.text(false);
    assert_eq!(
        t.pages[0].first_line + breaks(&t.body[..view.anchor]),
        197_000
    );
    assert!(s.index.cache.len() <= 4);
    assert!(
        s.request(
            &mut file,
            stamp(b.len(), 1),
            "txt",
            Action::Line(200_002),
            || false
        )
        .is_err()
    );
}

#[test]
fn splits_inside_crlf_chinese_and_surrogates_are_lossless() {
    for (codec, mut bytes, ending) in [
        (UTF_8, vec![b'a'; BLOCK - 1], "\r\n测试\r🍚"),
        (UTF_8, vec![b'a'; BLOCK - 1], "🍚\n第二行"),
        (GB18030, vec![b'a'; BLOCK - 2], "🍚换行\r\n中文"),
        (
            UTF_16LE,
            [vec![255, 254], [65, 0].repeat(BLOCK / 2 - 2)].concat(),
            "🍚\r\n中文",
        ),
        (
            UTF_16BE,
            [vec![254, 255], [0, 65].repeat(BLOCK / 2 - 2)].concat(),
            "🍚\r\n中文",
        ),
    ] {
        if codec == UTF_16LE || codec == UTF_16BE {
            for unit in ending.encode_utf16() {
                bytes.extend(if codec == UTF_16LE {
                    unit.to_le_bytes()
                } else {
                    unit.to_be_bytes()
                });
            }
        } else {
            bytes.extend_from_slice(&codec.encode(ending).0);
        }
        let mut s = open(&bytes);
        assert_eq!(s.index.codec, codec);
        let Update::Clipboard(text) = s
            .request(
                &mut Cursor::new(&bytes),
                stamp(bytes.len(), 1),
                "txt",
                Action::Copy(None),
                || false,
            )
            .unwrap()
        else {
            panic!()
        };
        assert!(text.ends_with(&ending.replace("\r\n", "\n").replace('\r', "\n")));
        assert!(!text.contains('\u{fffd}'));
    }
}

#[test]
fn search_crosses_chunks_both_ways_and_wraps() {
    let b = format!(
        "{}Ab文c\r\n{}\naB文C",
        "x".repeat(BLOCK - 2),
        "文".repeat(BLOCK)
    );
    let data = b.as_bytes();
    let mut s = open(data);
    let mut find = |from, backwards| {
        let slice = page(
            &mut s,
            data,
            Action::Search {
                query: "ab文c".into(),
                from,
                backwards,
            },
        );
        let at = slice.hit.unwrap();
        assert_eq!(at.start, slice.start + slice.anchor);
        let local = at.start - slice.start..at.end - slice.start;
        assert_eq!(
            slice.doc.text(false).body[local].to_ascii_lowercase(),
            "ab文c"
        );
        at
    };
    let one = find(0, false);
    let two = find(one.end, false);
    assert_eq!(one.start, BLOCK - 2);
    assert!(two.start > one.end);
    assert_eq!(find(two.end, false), one);
    assert_eq!(find(two.start, true), one);
    assert_eq!(find(one.start, true), two);
}

#[test]
fn tail_can_grow_across_incomplete_unicode_truncate_and_rotate() {
    let mut data = "初始记录\r\n".repeat(5000).into_bytes();
    data.push(0xf0);
    let mut s = Session::start(&mut Cursor::new(&data), stamp(data.len(), 1), Some(UTF_8)).unwrap();
    page(&mut s, &data, Action::End);
    data.extend_from_slice(&"🍚\r\n新行".as_bytes()[1..]);
    let tail = page(&mut s, &data, Action::Watch { follow: true });
    assert!(tail.doc.text(false).body.ends_with("🍚\n新行"));
    assert!(
        s.request(
            &mut Cursor::new(b"new"),
            stamp(3, 1),
            "log",
            Action::Copy(None),
            || false
        )
        .is_err()
    );
    let tail = page(&mut s, b"new", Action::Watch { follow: true });
    assert_eq!(tail.doc.text(false).body, "new");
    let Update::Show(tail, note) = s
        .request(
            &mut Cursor::new(b"ABC"),
            stamp(3, 2),
            "log",
            Action::Watch { follow: true },
            || false,
        )
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(note, Some("日志已轮转"));
    assert_eq!(tail.doc.text(false).body, "ABC");
}
#[test]
fn switching_encoding_reindexes_and_binary_is_rejected() {
    assert!(Session::start(&mut Cursor::new([0; 32]), stamp(32, 1), None).is_err());
    let data = GB18030.encode("中文\n第二行").0;
    let mut s = open(&data);
    let view = page(
        &mut s,
        &data,
        Action::Reload {
            codec: Some(UTF_8),
            at: 0,
        },
    );
    assert_ne!(view.doc.text(false).body, "中文\n第二行");
    let view = page(&mut s, &data, Action::Reload { codec: None, at: 0 });
    assert_eq!(view.doc.text(false).body, "中文\n第二行");
}

#[test]
fn table_and_raw_share_multibyte_boundaries_reload_and_partial_marker() {
    let data = format!(
        "id,note\r\n0001,\"{}跨段\r\n备注\"\r\n0002,测试\r\n",
        "a".repeat(BLOCK - 17)
    );
    let mut input = Cursor::new(data.as_bytes());
    let st = stamp(data.len(), 1);
    let mut state = open(data.as_bytes());
    let mut load = |action| {
        let Update::Show(slice, _) = state
            .request(&mut input, st, "csv", action, || false)
            .unwrap()
        else {
            panic!()
        };
        slice
    };
    let first = load(Action::Around(0));
    assert!(!first.last);
    let sheet = first.table.unwrap();
    assert_eq!(sheet.size(), (3, 2));
    assert_eq!(sheet.cells[&(2, 1)].text, "0001");
    assert!(sheet.cells[&(2, 2)].text.ends_with("跨段\n备注"));
    assert!(!sheet.partial);
    assert!(load(Action::End).table.is_none());
    assert!(Arc::ptr_eq(
        &load(Action::Table { at: 0, codec: None }).table.unwrap(),
        &sheet
    ));
    assert!(
        load(Action::Reload {
            codec: Some(UTF_8),
            at: 0
        })
        .table
        .is_some()
    );

    let bytes = format!(
        "id,note\n003,first\n004,\"{}\"\n",
        "a".repeat(9 * 1024 * 1024)
    );
    let mut state = open(bytes.as_bytes());
    let Update::Show(slice, _) = state
        .request(
            &mut Cursor::new(bytes.as_bytes()),
            stamp(bytes.len(), 1),
            "csv",
            Action::Around(0),
            || false,
        )
        .unwrap()
    else {
        panic!()
    };
    let sheet = slice.table.unwrap();
    assert!(sheet.partial);
    assert_eq!(sheet.cells[&(2, 1)].text, "003");
    assert!(!sheet.cells.contains_key(&(3, 1)));
    assert!(!state.index.done());
}

#[test]
fn returning_to_table_picks_up_appends_without_reparsing_during_follow() {
    let mut session = open(b"X,Y\n");
    let mut request = |b: &[u8], action| {
        session
            .request(
                &mut Cursor::new(b),
                stamp(b.len(), 1),
                "csv",
                action,
                || false,
            )
            .unwrap()
    };
    assert!(matches!(
        request(b"X,Y\n", Action::Around(0)),
        Update::Show(Slice { table: Some(_), .. }, _)
    ));
    assert!(matches!(
        request(b"X,Y\n1,2\n", Action::Watch { follow: true }),
        Update::Show(Slice { table: None, .. }, _)
    ));
    let full = b"X,Y\n1,2\n3,4\n";
    assert!(matches!(
        request(full, Action::Watch { follow: false }),
        Update::Note(_)
    ));
    let Update::Show(slice, _) = request(full, Action::Table { at: 0, codec: None }) else {
        panic!()
    };
    assert_eq!(slice.table.unwrap().cells[&(3, 1)].text, "3");
}

#[test]
fn unknown_format_probe_is_bounded_and_respects_character_boundaries() {
    for (bytes, expected) in [
        (b"(defun c:demo () (princ))".as_slice(), Probe::Text),
        ("中文\r\n测试".as_bytes(), Probe::Text),
        (b"\xd6\xd0\xce\xc4", Probe::Text),
        (b"\xff\xfeA\0B\0", Probe::Text),
        (b"\xfe\xff\0A\0B", Probe::Text),
        (b"a\0b\0c\0", Probe::Text),
        (b"caf\xe9", Probe::Ambiguous),
        (b"x\0z", Probe::Binary),
        (b"GIF89a12345", Probe::Binary),
        (b"%PDF-1.5\n", Probe::Binary),
        (b"\x7fELF", Probe::Binary),
        (b"PK\x03\x04", Probe::Binary),
        (b"\x00\x01\x02\x03", Probe::Binary),
        (b"", Probe::Binary),
    ] {
        assert_eq!(
            probe(&mut Cursor::new(bytes), bytes.len() as u64).unwrap(),
            expected,
            "{bytes:?}"
        );
    }
    let bytes = format!("{}中文", "a".repeat(8191));
    let mut file = Cursor::new(bytes.as_bytes());
    assert_eq!(probe(&mut file, bytes.len() as u64).unwrap(), Probe::Text);
    assert_eq!(file.position(), 8192);
}
