#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use sha2::{Digest, Sha256};
    use std::{env, fs, path::PathBuf, process::Command};

    fn run(command: &mut Command) -> std::io::Result<()> {
        let result = command.status()?;
        if !result.success() {
            return Err(std::io::Error::other(format!(
                "{command:?} failed: {result}"
            )));
        }
        Ok(())
    }

    println!("cargo:rerun-if-changed=build.rs");
    if env::var("TARGET")? != "x86_64-pc-windows-msvc" {
        return Ok(());
    }
    for var in ["CMAKE", "NASM", "PATH"] {
        println!("cargo:rerun-if-env-changed={var}");
    }
    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").ok_or("missing manifest dir")?)
        .join("../..");
    let source = root.join("vendor/libjpeg-turbo/libjpeg-turbo-3.2.2.tar.gz");
    println!("cargo:rerun-if-changed={}", source.display());
    let local_nasm = root.join(".xfm-local/tools/jpeg/nasm.exe");
    let nasm = env::var_os("NASM")
        .map(PathBuf::from)
        .or_else(|| local_nasm.is_file().then_some(local_nasm))
        .or_else(|| {
            env::split_paths(&env::var_os("PATH")?)
                .map(|p| p.join("nasm.exe"))
                .find(|p| p.is_file())
        });
    let cmake = env::var_os("CMAKE")
        .map(PathBuf::from)
        .or_else(|| {
            let vs = PathBuf::from(env::var_os("ProgramFiles(x86)")?)
                .join("Microsoft Visual Studio/Installer/vswhere.exe");
            let output = Command::new(vs)
                .args([
                    "-products",
                    "*",
                    "-latest",
                    "-utf8",
                    "-find",
                    "Common7/IDE/CommonExtensions/Microsoft/CMake/CMake/bin/cmake.exe",
                ])
                .output()
                .ok()?;
            String::from_utf8(output.stdout)
                .ok()?
                .lines()
                .map(PathBuf::from)
                .find(|p| p.is_file())
        })
        .unwrap_or_else(|| "cmake.exe".into());

    // 将 NASM 工程与源码置于独立临时目录, 避开 VS 对非 ASCII 工程路径的限制
    let work = tempfile::Builder::new().prefix("xfm-jpeg-").tempdir()?;
    let dir = work.path();
    let bytes = fs::read(&source)?;
    const SHA256: [u8; 32] = [
        0x6d, 0x47, 0xc2, 0xb5, 0x67, 0x90, 0x45, 0x1c, 0x11, 0x8a, 0x7a, 0x5d, 0x6a, 0x90, 0x5c,
        0x7a, 0x0f, 0x0c, 0xa5, 0x1b, 0xa7, 0xad, 0xea, 0xf5, 0x32, 0x1f, 0x57, 0x6d, 0x95, 0xed,
        0x38, 0x5a,
    ];
    if Sha256::digest(&bytes).as_slice() != SHA256 {
        return Err("libjpeg-turbo archive checksum mismatch".into());
    }
    fs::write(dir.join("source.tar.gz"), bytes)?;
    run(Command::new(&cmake)
        .current_dir(dir)
        .args(["-E", "tar", "xf", "source.tar.gz"]))?;
    let mut configure = Command::new(&cmake);
    configure.current_dir(dir).args([
        "-S",
        "libjpeg-turbo-3.2.2",
        "-B",
        "build",
        "-A",
        "x64",
        "-DENABLE_SHARED=OFF",
        "-DENABLE_STATIC=ON",
        "-DWITH_TESTS=OFF",
        "-DWITH_TOOLS=OFF",
        "-DWITH_CRT_DLL=ON",
    ]);
    if let Some(tool) = nasm {
        println!("cargo:rerun-if-changed={}", tool.display());
        fs::copy(tool, dir.join("nasm.exe"))?;
        configure.arg("-DREQUIRE_SIMD=ON").arg(format!(
            "-DCMAKE_ASM_NASM_COMPILER={}/nasm.exe",
            dir.display().to_string().replace('\\', "/")
        ));
    } else {
        println!("cargo:warning=NASM not found, building libjpeg-turbo without SIMD");
        configure.arg("-DWITH_SIMD=OFF");
    }
    run(&mut configure)?;
    run(Command::new(cmake).current_dir(dir).args([
        "--build",
        "build",
        "--config",
        "Release",
        "--target",
        "turbojpeg-static",
        "--parallel",
        "6",
    ]))?;
    let out = PathBuf::from(env::var_os("OUT_DIR").ok_or("missing out dir")?);
    fs::copy(
        dir.join("build/Release/turbojpeg-static.lib"),
        out.join("turbojpeg-static.lib"),
    )?;
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=turbojpeg-static");
    Ok(())
}
