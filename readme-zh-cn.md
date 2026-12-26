<p align="center">
  <a href="README.md">English</a> &nbsp; | &nbsp; <b>简体中文</b> &nbsp; | &nbsp; <a href="readme-zh-tw.md">繁體中文</a>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/showcase/hero-cn-dark.png">
    <img src="docs/showcase/hero-cn-light.png" width="100%" alt="XFM - 文件管理, 随心所欲">
  </picture>
</p>

<p align="center">
  <strong>为 Windows 和 macOS 打造的原生双栏文件管理器</strong><br>
  免费使用, 无广告, 无需注册
</p>

<p align="center">
  <a href="https://github.com/Mr-ByeBye/XFM/releases/latest"><img src="docs/showcase/download-cn.png" width="136" alt="下载 XFM"></a>
  &nbsp;
  <a href="https://mr-byebye.github.io/XFM/#try"><img src="docs/showcase/live-cn.png" width="136" alt="在线体验"></a>
</p>

<p align="center">
  <a href="https://mr-byebye.github.io/XFM/#try">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/showcase/workspace-dark.png">
    <img src="docs/showcase/workspace-light.png" width="100%" alt="XFM 网页演示, 左栏展开项目目录, 右栏浏览照片, 文件驿站暂存了两个文件">
  </picture>
  </a>
</p>

[**试试双栏拖放**](https://mr-byebye.github.io/XFM/#try) - 选中右栏的一张照片, 按 <kbd>空格</kbd> 预览. 再按一次返回, 把它拖进左栏的摄影作品文件夹. 演示只使用示例文件

## 两个目录, 一个工作区

### <img src="assets/icons/color/dual.svg" width="20" alt=""> 一键打开常用的两个目录

把项目和备份目录存成首页组合, 下次一起打开. 开启联动浏览, 两栏就能同步进入同名子目录, 直接对照文件差异

### <img src="assets/icons/color/collection.svg" width="20" alt=""> 分散的文件, 一次整理

从几个目录挑出照片, 文档和压缩包, 先放到文件驿站, 最后一起拖到目标目录. 清空驿站会保留原文件

### <img src="assets/icons/color/cloud.svg" width="20" alt=""> 本地和云端并排操作

左边打开项目, 右边连接服务器或存储桶, 拖放即可传输. 支持 WebDAV, SFTP, FTP, FTPS, Amazon S3 和 Cloudflare R2 等兼容服务. 可用操作取决于协议和服务器权限

<details>
<summary><b>查看桌面版截图</b></summary>

![桌面版双栏目录](docs/screenshots/dual-pane.png)

![首页中的目录组合和工作区](docs/screenshots/xfm-2315-home.png)

</details>

<details>
<summary><b>安装 Windows 或 macOS 版</b></summary>

[**下载最新正式版**](https://github.com/Mr-ByeBye/XFM/releases/latest)

| 平台 | 下载格式 | 安装方法 |
| --- | --- | --- |
| Windows x64 | ZIP | 完整解压到可写目录, 运行 `XFM.exe` |
| macOS (Apple 芯片) | DMG | 打开磁盘映像, 将 XFM 拖到应用程序文件夹. 应用使用本地签名, 尚未经过 Apple 公证 |

界面默认跟随系统语言. 在 **设置 > 外观与主题** 中可切换简体中文, 繁体中文, 英语和日语. 在 **设置 > 关于 XFM** 中可检查更新

[添加语言包](locales/README.zh-CN.md) | [法语示例](locales/examples/fr-FR.json)

</details>

<details>
<summary><b>从源码构建</b></summary>

XFM 使用 Rust 和 GPUI 开发. 请安装项目指定的 Rust 工具链和对应平台的原生构建工具. Windows 需要 Visual Studio C++ 和 CMake 来构建 [libjpeg-turbo](vendor/libjpeg-turbo/README.md). 将 NASM 加入 `PATH` 或将 `NASM` 环境变量指向可执行文件可启用 SIMD. FTP 和 FTPS 使用系统 curl

```sh
cargo build -p xfm --release --locked
```

公开源码支持目录搜索. 正式版还包含未公开的全盘搜索引擎和索引实现

</details>

---

<p align="center"><a href="https://mr-byebye.github.io/XFM/">官网</a> &nbsp; | &nbsp; <a href="https://mr-byebye.github.io/XFM/#faq">常见问题</a> &nbsp; | &nbsp; <a href="locales/README.zh-CN.md">添加语言包</a></p>

[反馈问题](https://github.com/Mr-ByeBye/XFM/issues/new)时请注明 XFM 版本, 操作系统和复现步骤. 请遮挡截图中的个人路径

此前公开的源码继续适用 [MIT 许可](LICENSE). 第三方组件沿用各自的许可
