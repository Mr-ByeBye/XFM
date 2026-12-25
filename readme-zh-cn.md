# XFM

[English](README.md) · 简体中文 · [繁體中文](readme-zh-tw.md)

打发时间做的一款文件管理器, 支持 Windows x64 和搭载 M 系列芯片的 Mac. 使用 Rust 和 GPUI 开发.

[官方网站](https://mr-byebye.github.io/XFM/) · [在线体验](https://mr-byebye.github.io/XFM/#try) · [下载 XFM](https://github.com/Mr-ByeBye/XFM/releases) · [反馈问题](https://github.com/Mr-ByeBye/XFM/issues)

[**v2026122512 - 更新内容**](https://github.com/Mr-ByeBye/XFM/releases/tag/v2026122512) - 通过 FTP 和 FTPS 上传和管理文件, 批量设置 FTP, FTPS 和 SFTP 文件权限

![XFM Home](docs/screenshots/xfm-2315-home.png)

- 支持单栏、左右双栏和上下双栏. 用工作区保存标签页和布局, 按快捷键切换.
- 按文件名搜索, 在当前目录快速筛选, 按空格预览文件和文件夹.
- 把文件驿站当作临时剪贴板, 暂存文件、文字和图片. 清空驿站会保留原文件.
- 支持传输队列、批量重命名、内置终端和定时备份配置.

## 开始使用

Windows 版解压到可写目录后运行 `XFM.exe`. Mac 版打开 DMG, 将 XFM 拖到应用程序文件夹. Mac 版仅使用本地签名, 尚未经过 Apple 公证.

界面默认跟随系统. 在 **设置 > 外观与主题** 下拉菜单中选择简体中文、繁体中文、英语或日语, 切换立即生效.

在 **设置 > 关于 XFM** 检查更新. 下载后自动核对 GitHub 提供的 SHA-256. Windows 版确认后下次启动更新. Mac 版请退出 XFM, 从校验后的 DMG 拖入替换.

![双栏、标签页和文件驿站](docs/screenshots/dual-pane.png)

## 下载与反馈

请在 [Releases](https://github.com/Mr-ByeBye/XFM/releases) 下载完整的 Windows x64 ZIP 或 macOS ARM64 DMG

[反馈问题](https://github.com/Mr-ByeBye/XFM/issues/new)时请注明 XFM 版本, 操作系统和复现步骤. 截图前请遮挡个人路径.

## 从源码构建

Windows x64 使用 Visual Studio C++ 和 CMake 构建 [libjpeg-turbo](vendor/libjpeg-turbo/README.md). 将 NASM 加入 PATH 或将 NASM 环境变量指向可执行文件可启用 SIMD. FTP 和 FTPS 使用系统 curl

使用项目指定的 Rust 工具链和对应平台的原生构建工具, 运行 `cargo build -p xfm --release --locked`. 公开源码支持目录搜索. 全盘搜索引擎和索引实现保留在私有仓库, 发布的程序包含完整搜索功能

此前公开的源码继续适用 [MIT 许可](LICENSE). 第三方组件沿用各自的许可.
