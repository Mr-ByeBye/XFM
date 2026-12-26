<p align="center">
  <b>English</b> &nbsp; | &nbsp; <a href="readme-zh-cn.md">简体中文</a> &nbsp; | &nbsp; <a href="readme-zh-tw.md">繁體中文</a>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/showcase/hero-en-dark.png">
    <img src="docs/showcase/hero-en-light.png" width="100%" alt="XFM - Your files, your way.">
  </picture>
</p>

<p align="center">
  <strong>A native dual-pane file manager for Windows and macOS.</strong><br>
  Free to use. No ads or sign-in.
</p>

<p align="center">
  <a href="https://github.com/Mr-ByeBye/XFM/releases/latest"><img src="docs/showcase/download-en.png" width="136" alt="Download XFM"></a>
  &nbsp;
  <a href="https://mr-byebye.github.io/XFM/#try"><img src="docs/showcase/live-en.png" width="136" alt="Try it online"></a>
</p>

<p align="center">
  <a href="https://mr-byebye.github.io/XFM/#try">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/showcase/workspace-dark.png">
    <img src="docs/showcase/workspace-light.png" width="100%" alt="XFM web demo with a project tree on the left, photo thumbnails on the right and two files on the File Shelf">
  </picture>
  </a>
</p>

[**Try the live demo**](https://mr-byebye.github.io/XFM/#try) - Select a photo on the right and press <kbd>Space</kbd> to preview it. Press <kbd>Space</kbd> again, then drag it into Photography on the left. The demo uses sample files.

## Two folders, one workspace

### <img src="assets/icons/color/dual.svg" width="20" alt=""> Pick up where you left off

Save a pair of folders on Home. Open both together, link the panes and compare matching subfolders.

### <img src="assets/icons/color/collection.svg" width="20" alt=""> Collect now, sort later

Drop files from different folders onto the File Shelf, then drag the whole batch to its destination. Clearing the shelf leaves the originals in place.

### <img src="assets/icons/color/cloud.svg" width="20" alt=""> Work across local and remote storage

Keep a project folder on one side and a server or cloud bucket on the other. Connect via WebDAV, SFTP, FTP, FTPS, Amazon S3 or compatible services such as Cloudflare R2. Available actions depend on the protocol and server permissions.

<details>
<summary><b>See the desktop app</b></summary>

![Desktop app with two folders open](docs/screenshots/dual-pane.png)

![Folder pairs and saved workspaces on Home](docs/screenshots/xfm-2315-home.png)

</details>

<details>
<summary><b>Install XFM on Windows or macOS</b></summary>

[**Get the latest release**](https://github.com/Mr-ByeBye/XFM/releases/latest)

| Platform | Package | Instructions |
| --- | --- | --- |
| Windows x64 | ZIP | Extract the entire archive to a writable folder and run `XFM.exe`. |
| macOS on Apple silicon | DMG | Open the disk image and drag XFM to Applications. The app is locally signed and has not been notarized by Apple. |

XFM follows your system language. Choose English, Simplified Chinese, Traditional Chinese or Japanese in **Settings > Appearance**. Check for updates in **Settings > About XFM**.

[Add a language](locales/README.md) | [French example](locales/examples/fr-FR.json)

</details>

<details>
<summary><b>Build from source</b></summary>

XFM uses Rust and GPUI. Install the pinned Rust toolchain and the native build tools for your platform. Windows builds require Visual Studio C++ and CMake for [libjpeg-turbo](vendor/libjpeg-turbo/README.md). For SIMD support, add NASM to `PATH` or set `NASM` to the executable path. FTP and FTPS use the system curl.

```sh
cargo build -p xfm --release --locked
```

The public source supports folder search. Release binaries also include the private disk-wide search engine and index.

</details>

---

<p align="center"><a href="https://mr-byebye.github.io/XFM/">Website</a> &nbsp; | &nbsp; <a href="https://mr-byebye.github.io/XFM/#faq">FAQ</a> &nbsp; | &nbsp; <a href="locales/README.md">Add a language</a></p>

[Report an issue](https://github.com/Mr-ByeBye/XFM/issues/new) with your XFM version, operating system and steps to reproduce the problem. Hide personal paths in screenshots.

Previously published source remains under the [MIT license](LICENSE). Third-party components retain their own licenses.
