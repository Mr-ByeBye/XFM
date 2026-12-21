use vuio_media_info::{AudioTrack, MediaReport, VideoTrack};
#[test]
fn no_synthetic_technical_values() {
    let mut r = MediaReport::new();
    r.videos.push(VideoTrack::default());
    r.audios.push(AudioTrack::default());
    let json = r.to_json().unwrap();
    for key in [
        "Channels",
        "SamplingRate",
        "ChannelLayout",
        "ScanType",
        "BitDepth",
        "Compression_Mode",
        "Default",
        "Forced",
    ] {
        assert!(!json.contains(key), "{key}: {json}");
    }
    let text = r.to_text().unwrap();
    for key in [
        "0 bits",
        "0 channels",
        "0.0 kHz",
        "Progressive",
        "Lossy",
        "Stereo",
    ] {
        assert!(!text.contains(key), "{key}: {text}");
    }
}

#[test]
fn chapter_reads_only_the_display_text_and_variable_width_time() {
    let atom = [
        0x91, 0x83, 0x0f, 0x42, 0x40, // 1 ms, three bytes
        0x80, 0x8b, 0x85, 0x83, b'A', b'B', b'C', 0x43, 0x7c, 0x83, b'e', b'n', b'g',
    ];
    let mut file = vec![
        0x1a, 0x45, 0xdf, 0xa3, 0x84, 0x42, 0x86, 0x81, 1, 0x18, 0x53, 0x80, 0x67, 0x9c, 0x10,
        0x43, 0xa7, 0x70, 0x97, 0x45, 0xb9, 0x94, 0xb6, 0x92,
    ];
    file.extend(atom);
    let r = vuio_media_info::inspect_bytes(&file).unwrap();
    let first = &r.menus[0].chapters[0];
    assert_eq!(first.timestamp_ms, 1.);
    assert_eq!(first.title, "ABC");
    assert_eq!(first.language.as_deref(), Some("eng"));
    assert!(r.to_json().unwrap().contains("_00_00_00_001"));
}

#[test]
fn optional_xfm_fixture_directory() {
    let Some(root) = std::env::var_os("XFM_VIDEO_FIXTURES") else {
        return;
    };
    let read = |p: &str| vuio_media_info::inspect(std::path::Path::new(&root).join(p)).unwrap();
    let video = &read("rotated.mov").videos[0];
    assert_eq!(
        (video.width, video.height, video.rotation),
        (720, 1280, Some(-90.))
    );
    let duration = read("fragmented.mp4").general.duration_ms.unwrap();
    assert!((duration - 3083.).abs() < 1.);
    let a = &read("stream.m2ts").audios[0];
    assert_eq!((a.channels, a.sampling_rate), (2, 48000));
    assert_eq!(a.format, vuio_media_info::AudioCodec::AAC);
    for file in ["large.mkv", "movie2g.mkv"] {
        let v = &read(file).videos[0];
        assert!((35_400_000..35_500_000).contains(&v.bit_rate.unwrap()));
        assert!(v.stream_size.is_none() && v.extra.contains_key("BitRate_Estimated"));
    }
    let m = read("longtracks.mkv");
    assert_eq!(m.audios.len(), 2);
    assert_eq!(m.menus[0].chapters[1].title, "Second");
    assert_eq!(m.texts[0].language.as_deref(), Some("chi"));
    assert!((1_500_000..1_600_000).contains(&m.videos[0].bit_rate.unwrap()));
}

// 仅构造 EBML 结构与合成的同步头, 不包含用户影片数据.
fn element(id: &[u8], body: &[u8]) -> Vec<u8> {
    let mut out = id.to_vec();
    let n = u32::try_from(body.len()).unwrap();
    assert!(n < 0x0fff_ffff);
    out.extend((0x1000_0000 | n).to_be_bytes());
    out.extend(body);
    out
}
fn mkv(segment: &[u8]) -> Vec<u8> {
    [
        element(&[0x1A, 0x45, 0xDF, 0xA3], &[0x42, 0x86, 0x81, 1]),
        element(&[0x18, 0x53, 0x80, 0x67], segment),
    ]
    .concat()
}
#[test]
fn remux_preserves_explicit_truehd_channels_and_dv_mapping() {
    let dv = [
        element(&[0x41, 0xe7], b"dvcC"),
        element(&[0x41, 0xed], &[1, 0, 14, 55, 96, 0, 0, 0]),
    ]
    .concat();
    let video = [
        element(&[0xd7], &[1]),
        element(&[0x83], &[1]),
        element(&[0x86], b"V_MPEGH/ISO/HEVC"),
        element(&[0x41, 0xe4], &dv),
    ]
    .concat();
    let audio = [
        element(&[0xd7], &[2]),
        element(&[0x83], &[2]),
        element(&[0x86], b"A_TRUEHD"),
        element(&[0xe1], &[0x9f, 0x81, 8]),
    ]
    .concat();
    let tracks = element(
        &[0x16, 0x54, 0xae, 0x6b],
        &[element(&[0xae], &video), element(&[0xae], &audio)].concat(),
    );
    let probe = element(
        &[0xa3],
        &[
            0x82, 0, 0, 0, 0xf8, 0x72, 0x6f, 0xba, 0, 16, 0, 0, 0, 0, 0, 0,
        ],
    );
    let cluster = element(&[0x1f, 0x43, 0xb6, 0x75], &probe);
    let m = vuio_media_info::inspect_bytes(&mkv(&[tracks, cluster].concat())).unwrap();
    assert_eq!(m.audios[0].channels, 8);
    let dv = m.videos[0].dolby_vision.as_ref().unwrap();
    assert_eq!(dv.level, 6);
    assert_eq!(dv.bl_signal_compatibility_id, Some(6));
    assert!(dv.rpu_present && dv.el_present && dv.bl_present);
}

#[test]
fn indexed_chapter_after_unknown_cluster_does_not_parse_nested_fake_metadata() {
    let id = [0x10, 0x43, 0xa7, 0x70];
    let chapter = |title: &[u8]| {
        element(
            &id,
            &element(
                &[0x45, 0xb9],
                &element(
                    &[0xb6],
                    &[
                        element(&[0x91], &[0]),
                        element(&[0x80], &element(&[0x85], title)),
                    ]
                    .concat(),
                ),
            ),
        )
    };
    let index = |position: u64| {
        element(
            &[0x11, 0x4d, 0x9b, 0x74],
            &element(
                &[0x4d, 0xbb],
                &[
                    element(&[0x53, 0xab], &id),
                    element(&[0x53, 0xac], &position.to_be_bytes()),
                ]
                .concat(),
            ),
        )
    };
    let mut cluster = vec![0x1f, 0x43, 0xb6, 0x75, 0xff];
    cluster.extend(chapter(b"not_a_chapter"));
    let pos = (index(0).len() + cluster.len()) as u64;
    for (point, count) in [(pos, 1), (u64::MAX, 0), (0, 0)] {
        let m = vuio_media_info::inspect_bytes(&mkv(&[
            index(point),
            cluster.clone(),
            chapter(b"real"),
        ]
        .concat()))
        .unwrap();
        assert_eq!(m.menus.len(), count);
        if count != 0 {
            assert_eq!(m.menus[0].chapters[0].title, "real");
        }
    }
}
#[test]
fn mp3_xing_counts_layer_three_samples_and_valid_encoder_padding() {
    for (header, offset, rate, samples) in [
        ([0xff, 0xfb, 0x94, 0xc0], 21, 48000, 1152),
        ([0xff, 0xf3, 0x84, 0xc0], 13, 24000, 576),
        ([0xff, 0xe3, 0x84, 0xc0], 13, 12000, 576),
    ] {
        let mut bytes = vec![0; 512];
        bytes[..4].copy_from_slice(&header);
        bytes[offset..offset + 12].copy_from_slice(b"Xing\0\0\0\x01\0\0\0\x64");
        let tag = offset + 12;
        bytes[tag..tag + 4].copy_from_slice(b"LAME");
        bytes[tag + 21..tag + 24].copy_from_slice(&[0x24, 0x02, 0x40]);
        for trim in [1152, 0] {
            let r = vuio_media_info::inspect_bytes(&bytes).unwrap();
            let ms = f64::from(100 * samples - trim) * 1000. / f64::from(rate);
            assert!((r.general.duration_ms.unwrap() - ms).abs() < 0.001);
            bytes[tag..tag + 4].copy_from_slice(b"none");
        }
    }
}

#[test]
fn variable_adts_duration_uses_samples_not_first_frame_size() {
    let mut bytes = Vec::new();
    for n in [19u8, 127, 43, 59] {
        bytes.extend([0xff, 0xf1, 0x4c, 0x80, n >> 3, (n << 5) | 0x1f, 0xfc]);
        bytes.resize(bytes.len() + n as usize - 7, 0);
    }
    let r = vuio_media_info::inspect_bytes(&bytes).unwrap();
    assert!((r.general.duration_ms.unwrap() - 4096. / 48.).abs() < 0.001);
    bytes.pop();
    assert!(
        vuio_media_info::inspect_bytes(&bytes)
            .unwrap()
            .general
            .duration_ms
            .is_none()
    );
}
