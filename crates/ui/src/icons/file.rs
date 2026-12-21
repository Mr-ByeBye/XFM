//! 后缀只用于选择自绘图标, 不决定解码器,文件操作或打开方式
use super::{Glyph, icon};
use crate::theme::Palette;
use gpui::Styled;
use std::path::Path;
use xfm_core::{Entry, Kind};

// 仅在后台加载时转换 Shell 路径.界面的缓存键和文件操作始终保留原始路径.
pub(crate) fn native(
    platform: &dyn xfm_platform::Platform,
    key: &xfm_platform::FileIconKind,
) -> Option<xfm_platform::FileIcon> {
    #[cfg(windows)]
    if let xfm_platform::FileIconKind::Preview {
        path,
        pixels,
        image,
        bytes,
        modified,
    } = key
    {
        let path = shell_path(path)?;
        if let std::borrow::Cow::Owned(path) = path {
            return platform.file_icon(&xfm_platform::FileIconKind::Preview {
                path,
                pixels: *pixels,
                image: *image,
                bytes: *bytes,
                modified: *modified,
            });
        }
    }
    platform.file_icon(key)
}

#[cfg(windows)]
fn shell_path(path: &Path) -> Option<std::borrow::Cow<'_, Path>> {
    use std::{
        borrow::Cow,
        path::{Component, PathBuf, Prefix},
    };
    let mut parts = path.components();
    // 即使本身在本地盘, 快捷方式和网络位置描述文件的图标也可以引用远程路径.
    // .lnk 在 Windows 平台层单独读取本地资源, 其余类型不交给 Shell
    if path.extension().is_some_and(|ext| {
        [
            "url",
            "website",
            "scf",
            "appref-ms",
            "search-ms",
            "library-ms",
        ]
        .iter()
        .any(|suffix| ext.eq_ignore_ascii_case(std::ffi::OsStr::new(suffix)))
    }) {
        return None;
    }
    let Component::Prefix(prefix) = parts.next()? else {
        return None;
    };
    if parts.next() != Some(Component::RootDir) {
        return None;
    }
    // Shell 无法解析常见的 \\?\C:\....只转换在 Win32 下含义不变的盘符路径,
    // 拒绝 UNC,设备名,备用流,上级目录及末尾空格等歧义形式.
    if !matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
        || parts.any(|part| !matches!(part, Component::Normal(name) if xfm_filesystem::validate_component(name).is_ok()))
    {
        return None;
    }
    if let Prefix::VerbatimDisk(drive) = prefix.kind() {
        let root = PathBuf::from(format!("{}:", char::from(drive)));
        return Some(Cow::Owned(
            root.join(path.strip_prefix(prefix.as_os_str()).ok()?),
        ));
    }
    Some(Cow::Borrowed(path))
}

pub(crate) fn entry(file: &Entry, p: Palette) -> Glyph {
    if file.symlink {
        return icon("link").text_color(p.accent);
    }
    match file.kind {
        Kind::Directory => icon("folder").text_color(p.folder),
        Kind::Application => icon("application").text_color(p.accent),
        Kind::File => named(Path::new(&file.name), p),
        Kind::Unknown | Kind::Other => icon("file").text_color(p.muted),
    }
}

pub(crate) fn named(name: &Path, p: Palette) -> Glyph {
    let symbol = classify(name);
    let tint = match symbol {
        "image" | "camera" | "sheet" | "preview-music" => p.image,
        "archive" | "disc" | "disk-image" | "preview-video" | "playlist" | "font" => p.archive,
        "code" | "terminal" | "settings" | "database" | "library" => p.code,
        "file-link" | "download" | "document" | "application" | "captions" => p.accent,
        "installer" | "book" | "slides" => p.folder,
        "pdf" => p.error,
        _ => p.muted,
    };
    icon(symbol).text_color(tint)
}

// 只规范化 ASCII 后缀, 保留非 UTF-8 文件名, 不为图标分配字符串
fn suffix<'a>(path: &Path, buf: &'a mut [u8; 16]) -> &'a str {
    let Some(ext) = path
        .extension()
        .and_then(|v| v.to_str())
        .filter(|s| s.is_ascii() && s.len() <= buf.len())
    else {
        return "";
    };
    let dest = &mut buf[..ext.len()];
    dest.copy_from_slice(ext.as_bytes());
    dest.make_ascii_lowercase();
    std::str::from_utf8(dest).unwrap_or_default()
}

fn classify(path: &Path) -> &'static str {
    let mut buf = [0; 16];
    let ext = suffix(path, &mut buf);
    // 独立的 .001 也可能是普通编号, 只在前一段为压缩格式时识别为分卷
    if ext.len() >= 3
        && ext.as_bytes().iter().all(u8::is_ascii_digit)
        && let Some(stem) = path.file_stem()
        && basic(suffix(Path::new(stem), &mut [0; 16])) == "archive"
    {
        return "archive";
    }
    match ext.as_bytes() {
        [b'z' | b'r', b'0'..=b'9', b'0'..=b'9']
        | [b'z' | b'r', b'0'..=b'9', b'0'..=b'9', b'0'..=b'9'] => "archive",
        _ => basic(ext),
    }
}

// 只匹配最后一段, 例如 tar.gz 跟随 gz, photo.jpg.exe 跟随 exe.
// 同名后缀只给出一个默认图标, ts 按 TypeScript, mts 按视频处理
#[deny(unreachable_patterns)]
fn basic(ext: &str) -> &'static str {
    match ext {
        "b5i" | "b6i" | "ccd" | "cdi" | "cso" | "daa" | "esd" | "gdi" | "iso" | "isz" | "mdf"
        | "mds" | "nrg" | "swm" | "toast" | "udf" | "wim" => "disc",
        "avhd" | "avhdx" | "dmg" | "hdd" | "hds" | "img" | "ova" | "qcow" | "qcow2" | "qed"
        | "sparsebundle" | "sparseimage" | "vdi" | "vfd" | "vhd" | "vhdx" | "vmdk" => "disk-image",
        "7z" | "7zip" | "ace" | "alz" | "ar" | "arc" | "arj" | "br" | "bz" | "bz2" | "bzip"
        | "bzip2" | "cab" | "cb7" | "cba" | "cbr" | "cbt" | "cbz" | "cpio" | "crx" | "ear"
        | "egg" | "gem" | "gz" | "gzip" | "hqx" | "jar" | "lha" | "lz" | "lz4" | "lz5" | "lzh"
        | "lzip" | "lzma" | "lzo" | "nupkg" | "pak" | "pea" | "rar" | "rev" | "sea" | "sit"
        | "sitx" | "tar" | "tarball" | "taz" | "tb2" | "tbz" | "tbz2" | "tgz" | "tlz" | "tlz4"
        | "tlzma" | "txz" | "tz" | "tzo" | "tzst" | "unitypackage" | "vsix" | "war" | "whl"
        | "xar" | "xpi" | "xz" | "z" | "zip" | "zipx" | "zoo" | "zpaq" | "zst" | "zstd" => {
            "archive"
        }
        "ai" | "ani" | "apng" | "avci" | "avcs" | "avif" | "avifs" | "bmp" | "bpg" | "cdr"
        | "cur" | "dds" | "dib" | "emf" | "eps" | "exr" | "gif" | "hdp" | "hdr" | "heic"
        | "heics" | "heif" | "heifs" | "hif" | "icns" | "ico" | "j2k" | "jfi" | "jfif" | "jif"
        | "jls" | "jng" | "jp2" | "jpe" | "jpeg" | "jpf" | "jpg" | "jph" | "jpm" | "jpx"
        | "jxl" | "jxr" | "kra" | "ktx" | "ktx2" | "mj2" | "mng" | "ora" | "pam" | "pbm"
        | "pcx" | "pdd" | "pfm" | "pgm" | "pjpeg" | "pjpg" | "png" | "pnm" | "ppm" | "psb"
        | "psd" | "qoi" | "ras" | "sketch" | "svg" | "svgz" | "targa" | "tga" | "tif" | "tiff"
        | "wbmp" | "wdp" | "webp" | "wmf" | "xbm" | "xcf" | "xpm" => "image",
        "3fr" | "arw" | "cr2" | "cr3" | "crw" | "dcr" | "dcs" | "dng" | "erf" | "fff" | "gpr"
        | "iiq" | "kdc" | "mef" | "mos" | "mrw" | "nef" | "nrw" | "orf" | "pef" | "raf" | "raw"
        | "rw2" | "rwl" | "sr2" | "srf" | "srw" | "x3f" => "camera",
        "264" | "265" | "3g2" | "3gp" | "3gpp" | "3gpp2" | "amv" | "asf" | "av1" | "avc"
        | "avi" | "bik" | "braw" | "dif" | "divx" | "dv" | "dvr-ms" | "f4p" | "f4v" | "flc"
        | "fli" | "flv" | "h264" | "h265" | "h266" | "hevc" | "ismv" | "ivf" | "m1v" | "m2p"
        | "m2t" | "m2ts" | "m2v" | "m4s" | "m4v" | "mk3d" | "mkv" | "mov" | "mp4" | "mpe"
        | "mpeg" | "mpeg1" | "mpeg2" | "mpeg4" | "mpg" | "mpv" | "mpv2" | "mpv4" | "mts"
        | "mxf" | "ogm" | "ogv" | "qt" | "r3d" | "rm" | "rmvb" | "rv" | "smk" | "swf" | "tod"
        | "vob" | "vro" | "webm" | "wmv" | "wtv" | "xvid" | "y4m" | "evo" => "preview-video",
        "aa" | "aac" | "aax" | "ac3" | "ac4" | "acm" | "adts" | "aif" | "aifc" | "aiff"
        | "alac" | "alaw" | "amr" | "ape" | "atrac" | "au" | "awb" | "caf" | "dff" | "dsd"
        | "dsf" | "dts" | "eac3" | "ec3" | "flac" | "it" | "kar" | "m4a" | "m4b" | "m4p"
        | "m4r" | "mid" | "midi" | "mka" | "mlp" | "mp+" | "mp1" | "mp2" | "mp3" | "mp4a"
        | "mpa" | "mpc" | "mpga" | "ofr" | "ofs" | "oga" | "ogg" | "oma" | "opus" | "pcm"
        | "ra" | "rmi" | "s3m" | "shn" | "snd" | "spx" | "tak" | "thd" | "tta" | "vorbis"
        | "w64" | "wav" | "wave" | "wma" | "wv" | "xm" => "preview-music",
        "asx" | "cue" | "m3u" | "m3u8" | "mpcpl" | "pls" | "smil" | "wpl" | "xspf" => "playlist",
        "ass" | "dfxp" | "lrc" | "sami" | "sbv" | "scc" | "smi" | "srt" | "ssa" | "sub" | "sup"
        | "ttml" | "vtt" => "captions",
        "oxps" | "pdf" | "xps" => "pdf",
        "azw" | "azw3" | "azw4" | "djv" | "djvu" | "epub" | "fb2" | "ibooks" | "kfx" | "mobi" => {
            "book"
        }
        "doc" | "docm" | "docx" | "dotm" | "dotx" | "hwp" | "hwpx" | "odt" | "ott" | "pages"
        | "rtf" | "wps" | "wpt" | "dot" => "document",
        "csv" | "et" | "ett" | "numbers" | "ods" | "ots" | "tsv" | "xlam" | "xls" | "xlsb"
        | "xlsm" | "xlsx" | "xlt" | "xltm" | "xltx" => "sheet",
        "dps" | "dpt" | "odp" | "pot" | "potm" | "potx" | "pps" | "ppsm" | "ppsx" | "ppt"
        | "pptm" | "pptx" | "keynote" => "slides",
        "adoc" | "diff" | "log" | "markdown" | "md" | "mdown" | "mdx" | "mkd" | "nfo" | "org"
        | "patch" | "readme" | "rst" | "tex" | "text" | "txt" => "text",
        "dfont" | "eot" | "fnt" | "fon" | "otc" | "otf" | "pfa" | "pfb" | "ttc" | "ttf"
        | "woff" | "woff2" => "font",
        "aab" | "apk" | "apks" | "appimage" | "appinstaller" | "appx" | "appxbundle" | "deb"
        | "flatpak" | "ipa" | "mpkg" | "msi" | "msix" | "msixbundle" | "msp" | "pkg" | "rpm"
        | "snap" | "xapk" => "installer",
        "app" | "com" | "exe" | "scr" => "application",
        "dll" | "dylib" | "kext" | "ko" | "lib" | "ocx" | "pdb" | "pyd" | "so" | "sys" | "wasm" => {
            "library"
        }
        "accdb" | "arrow" | "db" | "db3" | "dbf" | "mdb" | "parquet" | "sqlite" | "sqlite-wal"
        | "sqlite2" | "sqlite3" => "database",
        "alias" | "desktop" | "lnk" | "url" | "webloc" | "website" => "file-link",
        "asm" | "c" | "cc" | "cjs" | "class" | "clj" | "cmake" | "cpp" | "cs" | "css" | "cts"
        | "cxx" | "dart" | "erl" | "ex" | "exs" | "fs" | "fsx" | "gd" | "glsl" | "go" | "gql"
        | "gradle" | "graphql" | "groovy" | "h" | "hh" | "hlsl" | "hpp" | "hs" | "htm" | "html"
        | "hxx" | "inl" | "ipynb" | "java" | "jl" | "js" | "json" | "json5" | "jsonc" | "jsonl"
        | "jsx" | "kt" | "kts" | "less" | "lua" | "m" | "make" | "mjs" | "mk" | "mm" | "ndjson"
        | "nim" | "pas" | "php" | "pl" | "proto" | "py" | "pyi" | "pyw" | "r" | "rb" | "rs"
        | "sass" | "scala" | "scss" | "shader" | "sol" | "sql" | "svelte" | "swift" | "ts"
        | "tsx" | "vb" | "vhdl" | "vue" | "wgsl" | "xaml" | "xhtml" | "xml" | "xsd" | "xsl"
        | "xslt" | "zig" => "code",
        "cfg" | "cnf" | "conf" | "config" | "editorconfig" | "env" | "inf" | "ini" | "plist"
        | "prefs" | "properties" | "reg" | "toml" | "yaml" | "yml" => "settings",
        "applescript" | "bash" | "bat" | "cmd" | "command" | "csh" | "fish" | "ksh" | "ps1"
        | "psd1" | "psm1" | "sh" | "vbe" | "vbs" | "wsf" | "zsh" => "terminal",
        "torrent" | "magnet" => "download",
        _ => "file",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    #[test]
    fn shell_icon_path_accepts_only_unambiguous_drive_paths() {
        let plain = Path::new(r"C:\目录\测试 文件.exe");
        assert_eq!(shell_path(plain).unwrap().as_ref(), plain);
        assert_eq!(
            shell_path(Path::new(r"\\?\C:\目录\测试 文件.exe"))
                .unwrap()
                .as_ref(),
            plain
        );
        for path in [
            r"\\example.invalid\share\x.exe",
            r"\\?\UNC\example.invalid\share\x.exe",
            r"\\?\C:\NUL.exe",
            r"\\?\C:\a. \x.exe",
            r"\\?\C:\..\x.exe",
            r"C:\x.exe:stream",
            r"C:relative.exe",
            r"C:\example.Url",
            r"C:\example.scf",
        ] {
            assert!(shell_path(Path::new(path)).is_none(), "{path}");
        }
    }

    #[test]
    fn categories_and_case() {
        for (expected, files) in [
            ("disc", "系统.Iso video.UDF game.NRG install.wim"),
            ("disk-image", "mac.dmg backup.img vm.VHDX vm.qcow2 vm.vmdk"),
            (
                "archive",
                "data.tar.zst a.tbz2 a.TGZ a.zipx a.tar.Bz2 a.xz x.jar x.cab a.tar.gz x.ZIP.001 x.7Z.002 x.part01.rar a.R00 a.z01 a.z103",
            ),
            (
                "image",
                "a.JPG a.jpe a.tiff a.BmP a.avif a.webp a.HEIF a.ICO a.qoi a.exr a.svgz a.jxl a.psd",
            ),
            ("camera", "a.cr3 a.nef a.arw a.DNG"),
            (
                "preview-music",
                "a.aiff a.ape a.m4a a.opus a.flac a.ogg a.wma a.wv a.Mp3",
            ),
            (
                "preview-video",
                "a.mkv a.mts a.m2ts a.3gp a.RMVB a.m4v a.WEBM a.Mp4 a.mov a.vob",
            ),
            ("application", "photo.jpg.exe"),
            ("document", "x.Docx x.odt"),
            ("pdf", "a.PDF"),
            ("sheet", "a.csv a.xlsm"),
            ("slides", "a.PPTX"),
            ("terminal", "a.ps1 a.cmd"),
            ("code", "a.d.ts a.Rs"),
            ("file-link", "a.jpg.lnk"),
            (
                "file",
                "README .iso .gitignore sample.001 file. file.iso.bak name.unknown x.7z.1 a.rar.xyz a.zA1 file.jpeg.tmp file.ıso a.abcdefghijklmnopqrst",
            ),
        ] {
            for name in files.split_whitespace() {
                assert_eq!(classify(Path::new(name)), expected, "{name}");
            }
        }
    }

    #[test]
    fn directories_and_links_override_suffix() {
        let mut item = Entry {
            path: "demo.iso".into(),
            name: "demo.iso".into(),
            extension: Some("iso".into()),
            kind: Kind::Directory,
            symlink: false,
            hidden: false,
            size: None,
            modified: None,
            details: Default::default(),
        };
        let p = Palette::new(false);
        assert_eq!(entry(&item, p).name, "folder");
        item.kind = Kind::File;
        assert_eq!(entry(&item, p).name, "disc");
        item.symlink = true;
        assert_eq!(entry(&item, p).name, "link");
    }
}
