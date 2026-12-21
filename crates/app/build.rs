use std::{
    env, fs, io,
    path::{Path, PathBuf},
    process::Command,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return Ok(());
    }

    // Windows N 未安装媒体组件时, 主程序仍可独立启动
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bin=XFM=/DELAYLOAD:mfplat.dll");
        println!("cargo:rustc-link-lib=delayimp");
    }

    let icon = Path::new("../../assets/icons/xfm.ico");
    println!("cargo:rerun-if-changed={}", icon.display());
    for name in ["GPUI_FXC_PATH", "WindowsSdkVerBinPath", "ProgramFiles(x86)"] {
        println!("cargo:rerun-if-env-changed={name}");
    }

    let out = PathBuf::from(env::var_os("OUT_DIR").ok_or("Cargo 未提供 OUT_DIR")?);
    fs::copy(icon, out.join("xfm.ico"))?;
    let year = env!("CARGO_PKG_VERSION_MAJOR");
    let mmdd = env!("CARGO_PKG_VERSION_MINOR").parse::<u16>()?;
    let seq = env!("CARGO_PKG_VERSION_PATCH").parse::<u16>()?;
    let numeric = format!("{year},{},{},{seq}", mmdd / 100, mmdd % 100);
    let label = format!("v{year}{mmdd:04}{seq:02}");
    fs::write(
        out.join("xfm.rc"),
        format!(
            r#"#pragma code_page(65001)
1 ICON "xfm.ico"
1 VERSIONINFO
FILEVERSION {numeric}
PRODUCTVERSION {numeric}
FILETYPE 1
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "040904B0"
        BEGIN
            VALUE "FileDescription", "XFM"
            VALUE "LegalCopyright", "Mobius © mrx.la"
            VALUE "ProductName", "XFM"
            VALUE "FileVersion", "{label}"
            VALUE "ProductVersion", "{label}"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x0409, 1200
    END
END
"#
        ),
    )?;

    let compiler = resource_compiler();
    let status = Command::new(&compiler)
        .current_dir(&out)
        .args(["/nologo", "/foxfm.res", "xfm.rc"])
        .status()
        .map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("无法启动 Windows SDK 资源编译器: {error}"),
            )
        })?;
    if !status.success() {
        return Err(format!("Windows 图标资源编译失败 ({status})").into());
    }
    println!(
        "cargo:rustc-link-arg-bin=XFM={}",
        out.join("xfm.res").display()
    );
    Ok(())
}

fn resource_compiler() -> PathBuf {
    let arch = match env::consts::ARCH {
        "aarch64" => "arm64",
        "x86_64" => "x64",
        _ => "x86",
    };
    // 开发环境已为 GPUI 指定 fxc 时,优先使用同一 SDK 的资源编译器.
    if let Some(tool) = env::var_os("GPUI_FXC_PATH")
        .map(PathBuf::from)
        .map(|fxc| fxc.with_file_name("rc.exe"))
        .filter(|path| path.is_file())
    {
        return tool;
    }
    if let Some(tool) = env::var_os("WindowsSdkVerBinPath")
        .map(PathBuf::from)
        .map(|bin| bin.join(arch).join("rc.exe"))
        .filter(|path| path.is_file())
    {
        return tool;
    }
    let sdk_tool = env::var_os("ProgramFiles(x86)")
        .map(PathBuf::from)
        .and_then(|root| fs::read_dir(root.join("Windows Kits/10/bin")).ok())
        .and_then(|versions| {
            versions
                .filter_map(Result::ok)
                .map(|version| version.path().join(arch).join("rc.exe"))
                .filter(|path| path.is_file())
                .max()
        });
    sdk_tool.unwrap_or_else(|| PathBuf::from("rc.exe"))
}
