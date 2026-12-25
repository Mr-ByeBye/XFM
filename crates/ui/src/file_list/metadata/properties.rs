use super::*;
use SortKey::*;
fn prop(k: SortKey) -> &'static str {
    match k {
        // 已保存的旧列仍可尝试读取, 不再提供为新增选项
        Status => "System.Status",
        Availability => "System.FileOfflineAvailabilityStatus",
        ShortName => "ShortName",
        Signer => "Signer",
        _ => xfm_core::FIELDS
            .iter()
            .find(|f| f.0 == k)
            .map_or("", |f| f.3),
    }
}
pub(super) fn read(
    file: &Entry,
    src: Source,
    api: &dyn xfm_platform::Platform,
    keys: &[SortKey],
) -> Value {
    let mut v = Value {
        stamp: (file.modified, file.size),
        ..Default::default()
    };
    if matches!(src, Source::Cloud) {
        v.cloud = api.cloud_status(&file.path);
        return v;
    }
    let out = &mut v.fields;
    for &k in keys {
        out.insert(k, String::new());
    }
    #[cfg(target_os = "macos")]
    if file.symlink && matches!(src, Source::Shortcut) {
        out.insert(
            LinkTarget,
            api.shortcut_target(&file.path).unwrap_or_default(),
        );
        return v;
    }
    if api.preview_summary_access(&file.path) != xfm_platform::PreviewAccess::Local {
        return v;
    }
    if file.kind == xfm_core::Kind::Directory {
        let requested: Vec<_> = keys
            .iter()
            .copied()
            .filter(|k| matches!(k, Owner | ShortName))
            .collect();
        read_properties(file, api, &requested, out);
        return v;
    }
    match src {
        Source::Shortcut => {
            out.insert(
                LinkTarget,
                api.shortcut_target(&file.path).unwrap_or_default(),
            );
        }
        Source::Image => {
            if let Ok((w, h)) = image::image_dimensions(&file.path) {
                out.insert(Dimensions, format!("{w} x {h}"));
                out.insert(Width, w.to_string());
                out.insert(Height, h.to_string());
            }
        }
        Source::Media => {
            let token = Arc::new(());
            if let Some(report) =
                xfm_preview::media_info::read(&file.path, Arc::downgrade(&token), None)
            {
                let mut streams = [0; 3];
                for g in report.groups {
                    let kind = g.name.split_whitespace().next().unwrap_or_default();
                    match kind {
                        "Video" => streams[0] += 1,
                        "Audio" => streams[1] += 1,
                        "Text" => streams[2] += 1,
                        _ => {}
                    }
                    for (key, text) in g.fields {
                        let k = match (kind, key.as_str()) {
                            (_, "Duration") => Duration,
                            ("Video", "Resolution") => Dimensions,
                            ("Video", "Format") => VideoCodec,
                            ("Audio", "Format") => AudioCodec,
                            ("Video", "Codec ID") => Fourcc,
                            ("Video", "Frame rate") => Fps,
                            ("Video", "Bit rate") => VideoRate,
                            ("Video", "Bit depth") => VideoDepth,
                            ("Video", "HDR format") => Hdr,
                            ("Video", "Color space") => ColorSpace,
                            ("Audio", "Channels") => Channels,
                            ("Audio", "Sampling rate") => SampleRate,
                            ("Audio", "Bit depth") => AudioDepth,
                            (_, "Overall bit rate") => Bitrate,
                            (_, "Language") => {
                                for k in [
                                    AllLang,
                                    match kind {
                                        "Video" => VideoLang,
                                        "Audio" => AudioLang,
                                        _ => SubtitleLang,
                                    },
                                ] {
                                    let s = out.entry(k).or_default();
                                    if !s.is_empty() {
                                        s.push_str(", ")
                                    }
                                    s.push_str(&text);
                                }
                                continue;
                            }
                            _ => continue,
                        };
                        if out.get(&k).is_none_or(String::is_empty) {
                            out.insert(
                                k,
                                if k == Duration {
                                    text.split('.').next().unwrap_or_default().to_owned()
                                } else {
                                    text
                                },
                            );
                        }
                    }
                }
                for (k, n) in [VideoStreams, AudioStreams, SubtitleStreams]
                    .into_iter()
                    .zip(streams)
                {
                    out.insert(k, n.to_string());
                }
            }
        }
        _ => {}
    }
    if let Some(s) = out.get(&Dimensions)
        && let Some((a, b)) = s.split_once(['x', '×'])
        && let (Ok(w), Ok(h)) = (a.trim().parse::<u32>(), b.trim().parse::<u32>())
        && w > 0
        && h > 0
    {
        let (mut a, mut b) = (w, h);
        while b != 0 {
            (a, b) = (b, a % b)
        }
        out.insert(Width, w.to_string());
        out.insert(Height, h.to_string());
        out.insert(Aspect, format!("{:.3}", w as f64 / h as f64));
        out.insert(AspectGroup, format!("{}:{}", w / a, h / a));
    }
    if keys.iter().any(|k| {
        matches!(
            k,
            Links | Allocated | AllocatedBar | AllocatedBytes | AllocatedKib
        )
    }) && let Some((n, l)) = xfm_filesystem::columns::disk(&file.path)
    {
        out.insert(AllocatedBytes, n.to_string());
        out.insert(AllocatedKib, n.div_ceil(1024).to_string());
        out.insert(Allocated, format_size(n));
        out.insert(AllocatedBar, format_size(n));
        out.insert(Links, l.to_string());
    }
    if keys.iter().any(|k| matches!(k, Unpacked | Ratio))
        && file
            .extension
            .as_ref()
            .is_some_and(|e| e.eq_ignore_ascii_case("zip"))
        && let Some((n, b)) = xfm_filesystem::columns::zip_sizes(&file.path)
    {
        out.insert(Unpacked, format_size(n));
        if n > 0 {
            out.insert(Ratio, format!("{:.1}%", 100. - 100. * b as f64 / n as f64));
        }
    }
    xfm_filesystem::columns::office_properties(&file.path, keys, out);
    read_properties(file, api, keys, out);
    v
}

fn read_properties(
    file: &Entry,
    api: &dyn xfm_platform::Platform,
    keys: &[SortKey],
    out: &mut HashMap<SortKey, String>,
) {
    let wanted: Vec<_> = keys
        .iter()
        .copied()
        .filter(|k| out.get(k).is_none_or(String::is_empty) && !prop(*k).is_empty())
        .collect();
    if !wanted.is_empty() {
        let props = wanted.iter().copied().map(prop).collect::<Vec<_>>();
        for (name, text) in api.column_properties(&file.path, &props) {
            for &k in &wanted {
                if prop(k) == name {
                    out.insert(k, text.clone());
                }
            }
        }
    }
}

#[test]
fn selectable_metadata_has_a_provider() {
    for &(key, _, _, _) in xfm_core::FIELDS {
        if !key.metadata() || !prop(key).is_empty() {
            continue;
        }
        assert!(
            matches!(
                key,
                LinkTarget
                    | Links
                    | Allocated
                    | AllocatedKib
                    | AllocatedBytes
                    | AllocatedBar
                    | Unpacked
                    | Ratio
                    | Aspect
                    | AspectGroup
                    | Hdr
                    | VideoDepth
                    | VideoStreams
                    | AudioStreams
                    | SubtitleStreams
                    | VideoLang
                    | AudioLang
                    | SubtitleLang
                    | AllLang
            ),
            "missing column provider: {key:?}"
        );
    }
}

#[cfg(windows)]
#[test]
fn local_directory_requests_only_applicable_properties() {
    let mut d = Entry {
        kind: xfm_core::Kind::Directory,
        path: std::env::temp_dir(),
        extension: None,
        name: "sample".into(),
        details: Default::default(),
        size: None,
        modified: None,
        symlink: false,
        hidden: false,
    };
    assert!(matches!(source(&d, &[(Owner, 100.)]), Some(Source::Other)));
    assert!(source(&d, &[(Rating, 100.)]).is_none());
    d.symlink = true;
    assert!(source(&d, &[(Owner, 100.)]).is_none());
}
