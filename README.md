# XFM

English · [简体中文](readme-zh-cn.md) · [繁體中文](readme-zh-tw.md)

A file manager I built in my spare time for Windows x64 and Apple silicon Macs. Written in Rust with GPUI.

[Website](https://mr-byebye.github.io/XFM/) · [Live demo](https://mr-byebye.github.io/XFM/#try) · [Download XFM](https://github.com/Mr-ByeBye/XFM/releases) · [Report a problem](https://github.com/Mr-ByeBye/XFM/issues)

[**v2026122207 · What’s new**](https://github.com/Mr-ByeBye/XFM/releases/tag/v2026122207) — Edit file attributes, browse in columns, update ZIPs in preview and read Word documents in maximized windows

![XFM with two panes, tabs and the File Shelf](docs/screenshots/dual-pane.png)

- Browse in one pane or split the window horizontally or vertically. Save tabs and layouts as workspaces and switch with a shortcut.
- Search indexed file names, filter the current folder and preview files or folders with Space.
- Use File Shelf as a temporary clipboard for files, text and images. Clearing it leaves the originals in place.
- Queue transfers, rename files in batches, open a terminal and schedule configuration backups.

## Getting started

On Windows, extract the ZIP to a writable folder and run `XFM.exe`. On macOS, open the DMG and drag XFM into Applications. The Mac preview is locally signed and has not been notarized.

XFM follows your system language by default. Switch instantly between English, Simplified Chinese, Traditional Chinese and Japanese in **Settings > Appearance**.

Check for updates in **Settings > About XFM**. XFM verifies the download against GitHub's SHA-256. On Windows, confirm to install at next launch. On Mac, quit XFM and replace the app from the verified DMG.

![Dark theme with outline icons](docs/screenshots/dark.png)

## Downloads and support

For the full app, choose the Windows x64 ZIP or macOS ARM64 DMG from [Releases](https://github.com/Mr-ByeBye/XFM/releases)

When [reporting a problem](https://github.com/Mr-ByeBye/XFM/issues/new), include your XFM version, operating system and the steps to reproduce it. Remove personal paths from screenshots.

## Building from source

Use `cargo build -p xfm --release --locked` with the pinned Rust toolchain and native build tools for your platform. This source tree supports folder search. The disk-wide search engine and its index are private and included only in the release binaries

Previously published source remains under its [MIT license](LICENSE). Third-party components retain their own licenses.
