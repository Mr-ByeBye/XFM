# XFM Windows 输入框刷新补丁

来源为 crates.io 的 gpui-component 0.5.1，包 SHA-256 为 d021d46b4088d3d93a57ccdf443da85695a77272108caca2f6fe5369f584966a。保留 Apache-2.0 许可证、原始 Cargo 清单、src 和 locales。未改动用户 Cargo 缓存。

Windows 上，src/input/state.rs 仅在滚动位置实际改变时通知，src/input/element.rs 保存已绘制布局后不再无条件通知。若裁剪改变了实际滚动偏移，下一帧按弱引用请求重新绘制。其他平台沿用原通知逻辑。另从 src/highlighter/diagnostics.rs 和 src/highlighter/highlighter.rs 删除已弃用的 std::usize 导入，继续使用 usize 的同名关联常量。升级时复测长文本缩放、双栏搜索、终端输入、光标和菜单缓存。

v2026121915 为 src/menu/popup_menu.rs 的普通标签、命令和子菜单标题及 src/button/button.rs 的单行按钮标签明确禁止自动换行。自定义菜单内容与多行说明保留各自的布局控制。升级时在 124 和 130 DPI 复查导航、主题与带快捷键的长菜单项。

v2026122607 为 src/menu/popup_menu.rs 增加可选行高, 在构造子菜单前传递给下一级. XFM 的列头和侧边栏分区菜单使用 24px 行高和原有 2px 行间距, 其他菜单沿用默认尺寸

v2026122820 为 macOS 自绘弹出菜单增加 Icon::popup_image, 仅显式选择的彩色资源使用 img 保留 SVG 原色, 普通图标仍走原有蒙版路径. 升级时复查主菜单, 双栏子菜单和单色模式
