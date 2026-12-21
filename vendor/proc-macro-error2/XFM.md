# 构建依赖的兼容补丁

来自 Cargo.lock 原先锁定的 crates.io proc-macro-error2 2.0.1, 归档 SHA-256 为 `11ec05c52be0a07b08061f7dd003e7d7092e0472bc731b4af7bb1ef876109802`. 保留 MIT 和 Apache-2.0 许可证及原始 README. 精简了测试和开发依赖, 禁止发布本地副本

GPUI 0.2.2 经 stacksafe-macro 使用此过程宏依赖. 上游 __export 公开重导出私有 extern crate proc_macro, Rust 1.100.1 提示未来会拒绝编译 (E0365). 仅将已有声明公开且隐藏其文档, 不调整宏逻辑. 上游解决后复核 cargo tree -i proc-macro-error2 及 workspace 编译, 再撤销补丁
