# libjpeg-turbo 3.2.2 for Windows x64

The archive is the unmodified [upstream source release](https://github.com/libjpeg-turbo/libjpeg-turbo/releases/tag/3.2.2). Its SHA-256 is `6d47c2b56790451c118a7a5d6a905c7a0f0ca51ba7adeaf5321f576d95ed385a`. See [LICENSE.md](LICENSE.md) and [README.ijg](README.ijg) for upstream terms.

This software is based in part on the work of the Independent JPEG Group.

## Building

Use the Windows MSVC x64 toolchain and Visual Studio C++ CMake tools. The platform build script looks for the CMake executable in `CMAKE`, the Visual Studio installation and then PATH. It verifies the archive, builds the static TurboJPEG target in a temporary directory and links it into the application. The helper programs, Java bindings and shared libraries are not distributed. No network access is needed for this source dependency.

Install NASM for SIMD acceleration. Set `NASM` to the full path of nasm.exe or make it available in PATH. A private build tool at `.xfm-local/tools/jpeg/nasm.exe` is also recognized. Without NASM, the build warns and uses the scalar implementation. After installing NASM, point `NASM` at the executable to invalidate a previous scalar build. For performance tests, verify `WITH_SIMD = 1` in the Cargo build script output.

## Updating

Keep the source archive, checksum, upstream notices and Windows notice generator in sync. Check the C ABI and enum values in `src/turbojpeg.h` against `crates/platform-windows/src/preview/turbo.rs`. Recheck scaled JPEG output, EXIF orientation, memory limits, WIC fallback and the Windows notice file. macOS uses its existing native backend.
