# XFM 的 vuio-media-info 分支

基于 crates.io 发布的 [vuio-media-info 0.1.8](https://crates.io/crates/vuio-media-info/0.1.8) 源码。保留原许可证、NOTICE、原清单和 README。XFM 只构建库，禁用二进制自动发现，移除命令行和开发工具依赖。Windows 和 macOS 使用同一路径。独立测试使用本目录锁文件，应用构建由 XFM 根锁文件决定。

v2026122025 增加纯音频预览。ADTS 按帧累加采样数。MP3 按 MPEG 版本与层选择每帧采样数，在识别到有效的 LAME 兼容扩展时，从播放时长中扣除编码延迟和尾部填充。详见 [音视频回归](../../docs/REGRESSION-2026122025.md)。

## 本地修订

- Matroska 只使用完整统计或可归属的轨道数据。完整遍历了 Cluster 头的单轨文件按 Cluster 体积及采样开销估算，显式标记 BitRate_Estimated。大型多轨无法可靠归属时不显示该轨码率。逐层解析章节结构和语言。
- [v2026122023 的 UHD REMUX 复测](../../docs/REGRESSION-2026122023.md)覆盖 SeekHead 索引、未知长度 Cluster、Dolby Vision 配置和 TrueHD 主声道。超大文件可结束顺序遍历，仅按有效索引补充元数据，缺失的分轨码率不以总码率替代。
- ISO BMFF 从分片的默认时长、解码时间和逐样本信息计算时间轴。读取 tkhd 旋转矩阵，按显示方向报告分辨率。
- MPEG-TS 除常规 AAC 外，检查私有流内的 ADTS。避免把部分扫描的有效载荷当成全片大小。
- 修订轨道初始值和文本、JSON 导出。未知声道、位深、扫描方式及轨道标志不再由默认值填充。
- 测试见 tests/xfm.rs。设置 XFM_VIDEO_FIXTURES 指向合成样片目录后，在此目录运行 `cargo test --release --locked` 即可额外验证大文件、分片、旋转、章节和 M2TS。未提供目录时只执行不依赖外部样片的断言。

升级上游前应重跑 [Windows 对照测试](../../docs/REGRESSION-2026122022.md)。XFM 使用结构化字段构建独立的技术信息报告，不把库自带的报告原文作为 UI 或剪贴板内容。
