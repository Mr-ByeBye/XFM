# GPUI 0.2.2 本地补丁

来源为 crates.io 发布的 gpui 0.2.2, 包 SHA-256 为
`979b45cfa6ec723b6f42330915a1b3769b930d02b2d505f9697f8ca602bee707`.
保留上游 README 和 LICENSE-APACHE. 不包含示例, 测试, 独立锁文件和开发文档.

- Cargo.toml 使用发布包的规范化清单, 禁止发布本地副本, 去除示例和测试目标, 关闭 image 默认特性. 所需格式由 xfm-ui 的目标依赖启用
- src/taffy.rs 的网格尺寸常量显式使用 f32, 避免本地路径依赖触发 Rust 的浮点类型回退警告
- src/elements/text.rs 的单行文本缓存同时核对换行和截断宽度, 每次重新测量使用原始样式范围. 窄列不再复用无宽度限制的布局. 在 921x580 双栏检查长文件名的省略标记, 放宽后检查短文件名和菜单还原

- src/platform/windows/directx_devices.rs 在选择适配器时保留首次创建且通过能力检查的 D3D11 设备和即时上下文, 避免每次启动和设备恢复都创建两次设备. 合并上游时核对多适配器回退、DirectWrite、窗口重绘和视频共享纹理. Windows 测量见 [v2026122009 回归记录](../../docs/REGRESSION-2026122009.md)
- src/platform/windows/events.rs 在非客户区左键按下及双击时保留原生边框缩放, 防止自绘标题栏同时触发拖动
- src/platform/windows/events.rs 在无按键移动, 松键, 窗口停用或隐藏时仅释放本窗口的鼠标捕获, 避免 OLE 拖放消费 MouseUp 后影响其他窗口
- src/platform/windows/window.rs 和 events.rs 在隐藏启动时应用还原尺寸, 首次由原生 ShowWindow 显示时消费待恢复的位置及最大化状态, 保存时识别最小化前的最大化状态
- src/elements/div.rs 在 Windows 的下一次无键移动捕获阶段清除丢失 MouseUp 后遗留的点击或拖动起点和按下样式, 使同一事件可重新触发提示. 不在 WM_CAPTURECHANGED 直接清除, 正常 ReleaseCapture 也可能先于 MouseUp 发生
- src/window.rs 在同一条件下取消已经启动的内部拖动, 避免残留拖影持续屏蔽所有悬停提示. 外部文件拖放仍由 FileDrop 处理
- src/platform/mac/platform.rs 将 applicationShouldHandleReopen:hasVisibleWindows: 的参数和返回值改为 AppKit 的 BOOL. 即使有其他可见窗口也投递回调, 由 XFM 判断主窗口是否已经隐藏. 保留可见窗口和最小化窗口的系统处理
- Windows v2026121908 在 scene.rs 和 window.rs 为 PaintSurface 保留来自工作进程的共享纹理句柄, platform/windows/video.rs 只在渲染线程尝试零等待的 GPU 复制. directx_renderer.rs 按绘制顺序和裁剪区合成, 不加入静态图集, 不再有视频或设备丢失时释放缓存, 导入失败时由播放端回退到位图. 升级后复测播放、关闭、切换、全屏、设备恢复和位图回退

上游支持关闭默认图片格式后可移除图片补丁. 更新时检查两个目标的 cargo tree -i image -f "{p} {f}" --depth 0, 并运行预览和剪贴板转换测试. 移除 Windows 事件补丁前验证顶部缩放和标题栏拖动

悬停回归使用独立桌面上的临时配置, 向工具栏刷新按钮投递 WM_LBUTTONDOWN, WM_CANCELMODE, 不投递鼠标抬起. 再投递无按键的 WM_MOUSEMOVE 移出后移回, 静止超过 500 ms 应恢复悬停提示并退出按下态. 拖动名称列标题后用相同方式取消, 拖影应消失, 工具栏各按钮恢复提示. 另测正常单击, 按住左键拖动排序, 禁用按钮和工具栏编辑模式提示
