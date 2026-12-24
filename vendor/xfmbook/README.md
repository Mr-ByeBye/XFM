# XFMBook 只读解析库

XFMBook 0.0.2 is a modified, read-only derivative of rbook 0.7.13 by Devin Sterling.
Upstream https://github.com/DevinSterling/rbook/tree/c7b905dbe0183d5e210431353cafc88bc94797f2
Licensed under Apache-2.0. See LICENSE. No upstream NOTICE file was present in the crate.

## 公共阅读接口

reading 模块中 Index, Item, Target, Chapter 和 Source 与具体文件格式无关. XFM 的适配器从已检查的文件句柄创建 Package, 实现 Source 并将加载的章节映射到宿主文档. 详见 ../../docs/XFMBOOK-READING.md

## 用途

本库解析 EPUB 2/3 容器清单, OPF, spine 和 NCX 或 XHTML 导航. 它不负责字体, CSS, 排版或页面渲染. 调用方实现 BookSource 后使用 Epub::from_source, 可通过 Epub::options().strict(true).from_source 启用严格解析

## 相对上游的改动

- 去除上游文件系统和 ZIP 后端, 写入模块及覆盖层, 通用翻页游标, 内容改写, prelude 和相关接口. 按只读范围整理文档
- 增加 BookSource, 资源按解码后的包内路径获取. 结构文件和 EpubManifestEntry::read_bytes 直接接收资源所有权
- 缺失导航文件时, 默认继续使用 spine. 访问被拒绝, CRC 失败等错误仍会中止索引. contains 只应在条目确实缺失时返回 false
- 结构文件按 UTF-8 转换后累计最多 16 MiB, 在每个资源返回后检查. 单个 XML 读取器最多处理 240000 个事件, 嵌套最多 128 层. 这些限制不代表整个进程的内存上限

## 本地验证

~~~powershell
cargo test -p xfmbook --release --offline --locked --all-features
cargo clippy -p xfmbook --all-targets --all-features --offline --locked -- -D warnings
cargo run -p xfmbook --release --offline --locked --features package --example inspect -- sample.epub
~~~

示例使用 async_zip 从文件按需读取, 单项最多 8 MiB, 保守拒绝 ZIP64, 条目数超过 20000, 重复名称和部分不规范路径. 示例只输出统计, 请使用测试文件. 真实接入需按资源类型限额并进一步验证文件身份, 路径归一化, 取消和错误提示. 不将包内路径直接映射到本地文件. 资源加载和 XML 解析需要在后台进行

tests 中的 2 和 3 两组 XML 和 XHTML 文件是本机生成的合成测试样本. 示例和测试不需要外部书库

## 0.0.2 读取方式

- 通过 package 功能启用可选的 async_zip 适配器, 默认仍可自行提供 BookSource. Package::open 接收文件路径和取消标记. ZIP 索引使用排序的 u16 目录位置, 文件名只保留在中央目录
- 资源清单和阅读顺序的可选字段按需分配, 常用 MIME 类型复用常量, 存储相对路径和绝对路径的公共后缀. spine 采用最终 manifest 的稳定下标
- Epub::chapter_markup 处理 UTF-8 和带 BOM 的 UTF-16, 返回可交给 chapter::parse_markup 的字符串. Epub::visit_chapters 逐章传递 XML 文档或带原始索引的 ChapterError. 回调返回 true 继续, false 停止, 遇到取消无条件退出. 损坏章节和不支持的二进制章节不会被计入文本成功数
- 解析文本或 SVG XML 不会执行脚本, 展开自定义 DTD 或联网加载资源. 这并非 HTML 清洗器. 纯图片章节由调用方通过 manifest_entry 的 read_bytes 接口另行处理. 通过 read_bytes 获取的原始字节保持不变
- 单项限额由 Package 执行. 自定义 BookSource 仍须自行负责限额和取消. 取消在读取前及分块读取之间检查, 不能强制打断已经开始的系统读取或正在进行的同步 XML 解析
- HTML5 命名实体表只收录带分号的 2125 项, 提供常量数据和排序偏移, 不依赖 Python 运行时. 未知名称保持原文并交给 XML 校验. 注释, CDATA 和处理指令不替换
- tests/packages 包含合成测试文件. crc 和 limit 等样本专用于验证无效归档, 不用于演示

## Data attribution

src/entities.rs contains a sorted, re-encoded table derived from CPython 3.12.14 html.entities.html5. The original name/value pairs with terminating semicolons were converted to UTF-8 string literals with a byte index. Copyright (c) Python Software Foundation and contributors. See LICENSE-PSF.txt for the Python license and notices. The quick-xml dependency is covered by LICENSE-quick-xml.md.

## 体积优化构建

对照报告的 0.0.2 s 使用相同源码. 将以下设置放在调用方工作区根 Cargo.toml, 保留其余 Release 参数. 此源码包默认不替调用方修改配置

~~~toml
[profile.release.package.xfmbook]
opt-level = "s"
~~~

Windows x64 以 XFM 的 thin LTO 选项评估. 示例程序尺寸与 XFM.exe 增量不同
