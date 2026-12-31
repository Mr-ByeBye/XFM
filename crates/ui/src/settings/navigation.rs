//! 搜索只读取静态设置名称和当前按键.打开结果才初始化目标页,避免为检索启动磁盘探测或系统菜单采样.
use super::*;
use gpui_component::input::{Input, InputEvent};
use std::collections::HashSet;
use xfm_core::tr;

macro_rules! sections {
    ($($id:ident, $category:ident, $name:literal $(/ $mac_title:literal)?, [$($term:literal),*]
        $(windows [$($win:literal),*])? $(macos [$($mac:literal),*])?;)+) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub(super) enum Group { $($id),+ }
        impl Group {
            const ALL: &'static [Self] = &[$(Self::$id),+];
            pub(super) fn category(self) -> Category {
                match self { $(Self::$id => Category::$category),+ }
            }
            fn title_key(self) -> &'static str {
                match self { $(Self::$id => {
                    $(if cfg!(target_os = "macos") { return $mac_title; })?
                    $name
                }),+ }
            }
            fn title(self) -> &'static str {
                tr(self.title_key())
            }
            fn terms(self) -> &'static [&'static str] {
                match self { $(Self::$id => &[
                    $($term,)*
                    $($(#[cfg(windows)] $win,)*)?
                    $($(#[cfg(target_os = "macos")] $mac,)*)?
                ]),+ }
            }
        }
    };
}

// 共享设置直接登记在分组中, 仅平台特有的控件和名称随平台编译
sections! {
    General, Appearance, "语言与图标", ["界面语言", "打开语言包目录", "制作语言包教程", "语言包加载失败", "界面缩放", "XFM 图标风格", "线框", "彩色", "文件列表图标", "使用系统图标的扩展名", "跟随系统"]
        windows ["隐藏快捷方式扩展名"];
    Window, Appearance, "窗口与任务栏" / "窗口与标题栏", ["窗口外观", "浅色", "深色", "跟随系统", "定时", "日出日落", "时区", "纬度", "经度", "活动分栏高亮", "高亮方式", "连体标签", "边框发光", "活动分栏发光", "发光亮度"]
        windows ["在标题栏显示路径", "隐藏顶部文字导航栏", "标题栏路径靠左显示", "菜单栏", "标题栏图标", "在任务栏显示文件夹名称", "任务栏图标", "XFM 文件夹", "Windows 文件夹"]
        macos ["在标题栏显示完整路径", "标题栏显示文件夹图标"];
    TabButtons, Toolbar, "标签栏图标", ["切换显示方式","分栏浏览按钮","树形列表","分栏浏览","标签栏","恢复默认顺序","拖动左侧按钮调整标签栏顺序, 工具栏顺序在工具栏布局中调整"];
    Buttons, Toolbar, "工具栏布局", ["隐藏", "项目", "弹性间隔", "分隔线", "搜索框", "自动分行", "从此项换行", "恢复工具栏布局...", "移除分隔线", "移除弹性间隔"];
    Footer, Toolbar, "底栏按钮", ["命令面板", "文件标签", "文件驿站", "功能指引", "仅图标", "图标和文字", "隐藏"];
    Labels, Toolbar, "按钮文字与图标", ["左侧工具栏显示文字", "右侧工具栏显示文字", "工具栏图标大小 (px)"];
    HomeMain, Dashboard, "首页功能", ["首页独占显示","启用首页", "关闭首页"];
    HomeLayout, Dashboard, "首页布局", ["首页", "常用目录组合", "工作区", "最近访问的目录", "最近文件", "常用位置", "显示数量", "显示", "折叠", "上移", "下移", "分区顺序", "恢复默认布局"];
    HomeHistory, Dashboard, "访问记录", ["启用最近访问的目录列表", "启用最近使用的文件列表", "后缀排除模式", "排除后缀", "扩展名"];
    Layout, Panels, "布局与主目录", ["面板布局", "默认启用树形列表", "主目录", "单栏", "左右双栏", "上下双栏", "恢复系统主目录"] windows ["此电脑独占显示"];
    Tabs, Panels, "标签页", ["标签页布局", "新标签页默认目录", "新标签页插入位置", "活动标签之后", "本栏末尾", "双击标签栏空白处", "横排连线", "单组展开", "竖向树形", "双层分组", "左栏标签位置", "右栏标签位置", "标签页轮廓", "新建标签页按钮位置", "标签页关闭按钮", "双击关闭标签页", "横向", "竖向", "竖向标签页", "全部标签页", "仅选中标签页", "跟随最后一个标签页", "始终固定在最右侧", "始终显示", "悬停时显示", "始终隐藏"];
    Address, Panels, "地址栏", ["保留子目录虚影", "地址栏回车在新标签页打开", "地址栏路径补全", "在地址栏显示导航按钮"] windows ["驱动器显示格式", "盘符", "卷名"];
    List, Panels, "文件列表", ["显示隐藏项数量", "显示文件夹大小", "整行选择", "双击空白处返回上一级目录", "显示行分割线", "交替行颜色", "显示文件列表滚动条", "框选"];
    Photos, Panels, "照片流", ["照片流显示文件夹","照片流显示其他文件","拍摄时间","时间轴","瀑布流"];
    View, Headers, "视图与缩放", ["Ctrl+滚轮缩放图标", "显示方式快捷键", "照片流", "自定义"] windows ["Ctrl+Shift", "Ctrl+Alt"] macos ["Ctrl+Option", "Ctrl+Command"];
    Sidebar, Visibility, "侧边栏与驿站", ["显示侧边栏", "侧边栏位置", "启用文件驿站", "保存驿站文本时询问格式", "文件驿站位置", "紧凑显示文件驿站", "工具面板"];
    SidebarLayout, Visibility, "侧边栏布局", ["单列","双列","自适应","标签云","最小列宽 (px)","显示标签数量","彩色标签背景","悬停显示完整名称和路径","紧凑磁盘布局"];
    FileTags, Visibility, "文件标签", ["启用文件标签", "文件标签显示方式", "名称列末尾色点", "标签图标", "名称后标签", "独立列", "隐藏"];
    Capacity, Visibility, "磁盘容量", ["显示磁盘容量", "容量显示方式", "容量数字位置", "盘符和容量同一行", "总容量", "实际容量", "百分比", "条外", "条内"];
    Places, Visibility, "分组与可见项目", ["文件标签", "云盘", "网络存储", "独立分组", "小图标", "首页", "收藏夹", "收藏项", "常用目录", "磁盘与位置", "常用位置", "隐藏", "主目录", "桌面", "下载", "图片", "音乐", "视频"]
        windows ["此电脑", "回收站", "便携设备", "文档"]
        macos ["废纸篓", "应用程序", "文稿"];
    Results, Search, "搜索结果位置", ["独立显示搜索结果", "独立结果", "停靠左侧", "停靠右侧", "停靠底部"];
    Images, Preview, "预览与图片", ["启用快速预览", "默认预览方式", "图片滚轮操作", "自动调整预览窗口大小", "透明背景棋盘格", "自动显示 EXIF 拍摄信息", "自动显示音视频 MediaInfo", "音频参数", "视频参数", "相机", "镜头", "复制 EXIF", "空格", "独立窗口", "切换图片", "缩放图片"]
        macos ["预览引擎", "智能选择", "系统 Quick Look", "XFM 内置"];
    Pane, Preview, "预览窗格位置", ["固定预览", "窗格", "预览位置", "停靠左侧", "停靠右侧", "停靠底部"];
    DevicePreview, Preview, "便携设备预览", ["自动预览设备文件","设备图片文件夹","优先使用设备缩略图","自动暂存上限","设备预览延迟","设备预览缓存","断开时清理缓存","切换时清理缓存"];
    Limits, Preview, "网络文件预览", ["网络加载限制", "自动加载网络文件夹瀑布流", "网络自动预览上限", "网络自动加载延迟", "预读相邻网络图片", "仅显示属性", "常用文件", "全部支持的文件"];
    Cache, Preview, "缩略图缓存", ["共享缩略图内存", "固定窗格缩略图内存", "独立窗口缩略图内存", "磁盘缩略图缓存", "磁盘缓存上限", "缓存网络图片缩略图", "清除缩略图缓存", "清理缩略图缓存"];
    Numbers, Preview, "预览行号", ["文档与代码", "文档显示行号", "代码显示行号", "十六进制显示行号", "HEX", "BIN", "偏移地址", "日志", "Markdown", "Office"];
    Rename, Operations, "新建与重命名", ["重命名", "直接新建文件夹", "慢速双击重命名", "慢速双击", "批量创建", "重命名时分开编辑扩展名", "重命名遇到非法字符时", "F2", "拒绝并提示", "移除后确认"];
    Transfer, Operations, "复制与粘贴", ["粘贴图片或文字为文件", "复制后校验", "SHA-256", "后台传输完成通知"]
        windows ["设备复制和拖出兼容模式"]
        macos ["程序坞", "Dock"];
    ZipSave, Operations, "压缩包保存模式", ["ZIP", "快速保存", "完整校验"];
    Safety, Operations, "删除与移动", ["删除前确认","默认删除方式", "删除非空文件夹时始终确认", "删除确认键", "回车", "空格", "移动前确认", "永久删除", "快速删除"]
        windows ["外部剪切到本机同盘时确认", "移入回收站"]
        macos ["移到废纸篓"];
    SystemMenu, Menu, "系统菜单", ["在右键菜单显示终端"]
        windows ["使用 Windows 原生右键菜单", "完整 Windows 菜单跟随 XFM 主题", "PowerShell", "CMD"]
        macos ["使用 macOS 原生右键菜单", "AppKit"];
    FolderView, Headers, "文件夹视图", ["列头与视图", "列头设置", "应用范围", "列方案", "方案与规则", "表头菜单", "启用 Git", "Git 状态", "git.exe", "仓库", "同时应用到子文件夹", "自定义模板", "多列排序", "手动排序", "显示列", "分组", "筛选", "缩放", "文件夹在前", "文件夹在后", "列头菜单", "列头右键菜单", "新建组合", "组合名称", "编辑组合", "文件列表表头菜单", "文件标签", "列标题", "表头右键菜单", "名称", "大小", "类型", "修改时间", "扩展名", "创建时间", "访问时间", "属性", "所在文件夹", "分辨率", "时长", "快捷方式目标"];
    MenuHealth, Menu, "右键菜单性能诊断", ["检测扩展","屏蔽扩展","重新检测","加载耗时"];
    MenuItems, Menu, "菜单项管理", ["菜单布局","应用管理","可用命令","启用优先","新建子菜单","删除子菜单","第三方应用", "添加应用", "自定义命令", "右键菜单图标", "跟随外观", "线框", "彩色", "无图标", "主菜单布局", "搜索菜单项", "按名称隐藏", "当前选区", "空白处", "加入分组", "移出分组", "插入分隔线", "恢复默认顺序", "来源", "固定到主菜单", "取消固定"]
        windows ["菜单布局", "原生扩展", "打开方式", "添加打开方式", "添加命令", "应用命令", "系统推荐", "Windows 扩展", "其他 Windows 操作", "直接显示", "放入子菜单"]
        macos ["打开方式", "在 Finder 中显示", "分享..."];
    System, Integration, "应用到 Windows" / "应用到 macOS", []
        windows ["资源管理器替换", "排除目录", "用 XFM 打开此电脑", "用 Win+E 打开 XFM", "登录 Windows 时自动启动 XFM","静默启动到系统托盘","开机自启", "不替换资源管理器", "仅添加 '用 XFM 打开' 右键菜单", "对所有常规文件夹使用 XFM (推荐)", "对指定排除目录以外的常规文件夹使用 XFM"]
        macos ["默认文件浏览器", "访达", "恢复访达", "Finder"];
    Storage, Backup, "配置存储", ["配置目录", "便携模式", "本地用户模式", "迁移到用户目录", "迁移到程序目录", "打开目录", "指定目录"];
    Startup, Integration, "启动与托盘" / "启动与菜单栏", ["启动密码", "设置密码...", "修改密码", "恢复其他窗口"]
        windows ["允许多个 XFM 实例", "显示托盘图标", "关闭时最小化到托盘"]
        macos ["显示菜单栏图标", "关闭时隐藏到菜单栏"];
    External, Integration, "外部打开与呼出" / "外部文件夹打开方式", ["优先在当前活动面板打开"]
        windows ["按 Win+E 时", "双击此电脑时", "呼出 XFM", "外部文件夹打开方式", "始终在新窗口打开", "在新标签页中打开外部文件夹", "已打开的目录直接切换到对应标签页", "显示 XFM 主界面", "新建此电脑标签页"]
        macos ["外部目录在新标签页打开", "优先复用已打开的标签页"];
    Keys, Keys, "快捷键", ["重置快捷键", "空格", "已修改", "仅看已修改", "转让按键"];
    Backup, Backup, "备份内容", ["备份与还原","配置备份","备份目录","网络存储","文件标签","仅设置","分享设置","立即备份","选择备份目录"];
    Schedule, Backup, "自动备份", ["备份时间","本地时间","间隔分钟数","上次成功备份","按间隔","每天定时","下次计划","保留份数","自定义","退出时备份"];
    Import, Backup, "还原配置", ["导入备份","备份历史","还原配置"];
    About, About, "版本与更新", ["作者", "项目地址", "启动时自动检查更新", "在线更新", "检查更新", "下载更新", "下次启动更新", "完全自动更新"];
    Tech, About, "技术说明", ["技术架构:", "为什么写 XFM?"];
}

impl Group {
    fn initially_collapsed(self) -> bool {
        matches!(
            self,
            Self::Storage
                | Self::DevicePreview
                | Self::Numbers
                | Self::Pane
                | Self::Places
                | Self::Tech
                | Self::MenuHealth
        )
    }

    fn available(self) -> bool {
        cfg!(windows) || !matches!(self, Self::Storage | Self::MenuHealth | Self::DevicePreview)
    }

    fn hit(self, query: &str) -> Option<SearchHit> {
        if !self.available() {
            return None;
        }
        let category = self.category().label();
        let mut partial = matches_text(category, query).then(|| self.title());
        for term in std::iter::once(self.title_key()).chain(self.terms().iter().copied()) {
            let label = tr(term);
            let text = compact(label);
            let original = (term != label).then(|| compact(term));
            if text == query || original.as_deref() == Some(query) {
                return Some(SearchHit {
                    group: self,
                    label,
                    exact: true,
                });
            }
            if partial.is_none()
                && (matches_compact(&text, query)
                    || original
                        .as_deref()
                        .is_some_and(|s| matches_compact(s, query))
                    || matches_text(&format!("{category}{label}"), query))
            {
                partial = Some(label);
            }
        }
        partial.map(|label| SearchHit {
            group: self,
            label,
            exact: false,
        })
    }
}

#[derive(Debug)]
struct SearchHit {
    group: Group,
    label: &'static str,
    exact: bool,
}

fn matching_groups(query: &str) -> Vec<SearchHit> {
    let mut hits: Vec<_> = Group::ALL.iter().filter_map(|g| g.hit(query)).collect();
    // 回车打开首项, 完整设置名应排在包含它的其他分组之前, 同级仍按页面顺序
    hits.sort_by_key(|hit| (!hit.exact, hit.exact && hit.group.title() != hit.label));
    hits
}

fn compact(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect()
}

pub(super) fn matches_text(text: &str, query: &str) -> bool {
    matches_compact(&compact(text), query)
}

fn matches_compact(text: &str, query: &str) -> bool {
    // 英文与键名要求连续匹配,避免 "Ctrl+F" 匹配到 "Ctrl+Shift+1".
    if query.is_ascii() {
        return text.contains(query);
    }
    // 中文和日文允许省略中间的修饰词,例如 "预览位置".
    let Some(first) = query.chars().next() else {
        return true;
    };
    if !text.contains(first) {
        return false;
    }
    let mut chars = text.chars();
    query.chars().all(|c| chars.any(|v| c == v))
}

pub(super) struct Navigation {
    input: Entity<InputState>,
    pub(super) scroll: gpui::ScrollHandle,
    pub(super) keys: Entity<InputState>,
    pub(super) modified: bool,
    expanded: HashSet<Group>,
    system_menu_touched: bool,
    pub(super) only: Option<Group>,
    _events: [Subscription; 3],
}

impl Navigation {
    // 小窗口优先让菜单列表和底部操作同时可见, 手动展开或收起后尊重用户选择
    pub(super) fn size_menu(&mut self, height: gpui::Pixels) {
        if self.system_menu_touched || self.only.is_some() {
            return;
        }
        if height < px(820.) {
            self.expanded.remove(&Group::SystemMenu);
        } else {
            self.expanded.insert(Group::SystemMenu);
        }
    }

    pub(super) fn open(&self, g: Group) -> bool {
        self.shows(g) && (self.only.is_some() || self.expanded.contains(&g))
    }
    pub(super) fn shows(&self, group: Group) -> bool {
        self.only.is_none_or(|only| only == group)
    }

    pub(super) fn new(w: &mut Window, cx: &mut Context<Settings>) -> Self {
        let input = cx.new(|cx| {
            InputState::new(w, cx)
                .placeholder(tr("搜索设置"))
                .validate(|t, _| t.chars().count() <= 96)
        });
        let keys = cx.new(|cx| {
            InputState::new(w, cx)
                .placeholder(tr("按命令或组合键查找"))
                .validate(|t, _| t.chars().count() <= 96)
        });
        let owner = w.window_handle();
        let view = cx.weak_entity();
        let events = [
            // 点击分类后窗口可能没有焦点元素, 此时冒泡的按键到不了内容区.
            // 只在本设置窗处理查找, 录制按键时优先交给录制器.
            cx.intercept_keystrokes(move |event, w, cx| {
                if w.window_handle() != owner || event.keystroke.key != "f" {
                    return;
                }
                let key = event.keystroke.unparse();
                if key != "ctrl-f" && !(cfg!(target_os = "macos") && key == "cmd-f") {
                    return;
                }
                let _ = view.update(cx, |this, cx| {
                    if this.keys.capturing() {
                        return;
                    }
                    let field = if this.category == Category::Keys && this.nav.query(cx).is_empty()
                    {
                        &this.nav.keys
                    } else {
                        &this.nav.input
                    };
                    field.update(cx, |field, cx| field.focus(w, cx));
                    w.prevent_default();
                    cx.stop_propagation();
                });
            }),
            cx.subscribe_in(&input, w, |this, input, event, w, cx| match event {
                InputEvent::Change => {
                    this.nav.scroll.set_offset(Default::default());
                    this.keys = Default::default();
                    this.confirm = None;
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    let q = compact(&input.read(cx).value());
                    if !q.is_empty()
                        && let Some((g, _, key)) = this.hits(&q, cx).into_iter().next()
                    {
                        this.locate(g, key, w, cx);
                    }
                }
                _ => {}
            }),
            cx.subscribe(&keys, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.nav.scroll.set_offset(Default::default());
                    this.keys = Default::default();
                    cx.notify();
                }
            }),
        ];
        Self {
            input,
            scroll: Default::default(),
            keys,
            modified: false,
            system_menu_touched: false,
            expanded: Group::ALL
                .iter()
                .copied()
                .filter(|g| !g.initially_collapsed())
                .collect(),
            only: None,
            _events: events,
        }
    }

    pub(super) fn refresh_locale(&self, w: &mut Window, cx: &mut gpui::App) {
        self.input
            .update(cx, |field, cx| field.set_placeholder(tr("搜索设置"), w, cx));
        self.keys.update(cx, |field, cx| {
            field.set_placeholder(tr("按命令或组合键查找"), w, cx)
        });
    }

    pub(super) fn search_box(&self) -> Div {
        div()
            .flex_shrink_0()
            .child(Input::new(&self.input).small().cleanable(true))
    }

    pub(super) fn query(&self, cx: &Context<Settings>) -> String {
        compact(&self.input.read(cx).value())
    }
    pub(super) fn key_query(&self, cx: &Context<Settings>) -> String {
        compact(&self.keys.read(cx).value())
    }

    pub(super) fn clear(&mut self, w: &mut Window, cx: &mut Context<Settings>) {
        self.only = None;
        if !self.input.read(cx).value().is_empty() {
            self.input.update(cx, |v, cx| v.set_value("", w, cx));
        }
    }
}

impl Settings {
    pub(super) fn section(
        &self,
        g: Group,
        p: Palette,
        cx: &Context<Self>,
        body: impl FnOnce() -> Div,
    ) -> Div {
        if !self.nav.shows(g) {
            return div();
        }
        let fold = self.nav.only.is_none();
        let open = self.nav.open(g);
        let header = div()
            .w_full()
            .border_b_1()
            .border_color(p.border)
            .flex()
            .items_center()
            .gap(theme::GAP)
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(p.accent)
            .bg(p.sidebar)
            .px(theme::INSET)
            .py(theme::GAP);
        div()
            .when(g == Group::MenuItems && open, |d| {
                d.flex().flex_col().flex_grow().flex_shrink_0()
            })
            .child(if fold {
                div().child(
                    header
                        .id(("settings-fold", g as usize))
                        .cursor_pointer()
                        .hover(|d| d.bg(p.hover))
                        .child(icon(if open { "down" } else { "chevron" }).size(px(14.)))
                        .child(g.title())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if g == Group::SystemMenu {
                                this.nav.system_menu_touched = true;
                            }
                            if !this.nav.expanded.remove(&g) {
                                this.nav.expanded.insert(g);
                            }
                            cx.notify();
                        })),
                )
            } else {
                header.child(g.title())
            })
            .when(open, |d| d.child(body()))
    }

    fn hits(&self, q: &str, cx: &Context<Self>) -> Vec<(Group, String, Option<String>)> {
        let mut hits = matching_groups(q)
            .into_iter()
            .map(|hit| {
                (
                    hit.group,
                    hit.label.to_owned(),
                    (hit.group == Group::MenuItems).then(|| hit.label.to_owned()),
                )
            })
            .collect::<Vec<_>>();
        let commands = crate::commands::shortcuts::catalog();
        let current = self.shortcuts(&commands, cx);
        let tags_disabled = self
            .owner
            .upgrade()
            .is_some_and(|o| o.read(cx).desktop.quick_tools.disable_tags);
        for spec in &commands {
            if tags_disabled && spec.id == "ManageFileTags" {
                continue;
            }
            let value = spec.value(&current);
            let display = crate::commands::shortcuts::display(value);
            if keys::key_matches(spec.title, value, &display, q) {
                hits.push((
                    Group::Keys,
                    format!("{}   {}", spec.title, display),
                    Some(spec.title.to_owned()),
                ));
            }
        }
        hits
    }

    pub(super) fn locate(
        &mut self,
        g: Group,
        key: Option<String>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.navigate(g.category(), w, cx);
        self.nav.only = Some(g);
        if g == Group::View {
            if let Some(form) = &self.header_form {
                form.update(cx, |form, cx| form.show_view(cx));
            } else if let Some(owner) = self.owner.upgrade() {
                self.header_target = Some((owner.read(cx).active, 3));
            }
        }
        if g == Group::MenuItems {
            let title = key.as_deref().unwrap_or(tr("菜单布局"));
            let tab = if [
                "应用管理",
                "原生扩展",
                "第三方应用",
                "添加打开方式",
                "添加应用",
                "自定义命令",
                "添加命令",
                "应用命令",
            ]
            .into_iter()
            .any(|name| tr(name) == title)
            {
                1
            } else {
                0
            };
            self.studio_tab(tab, cx)
        }
        if g == Group::Keys {
            self.nav.modified = false;
            self.nav
                .keys
                .update(cx, |v, cx| v.set_value(key.unwrap_or_default(), w, cx));
        }
        cx.notify();
    }

    pub(super) fn navigate(&mut self, category: Category, w: &mut Window, cx: &mut Context<Self>) {
        if self.category == Category::Backup {
            self.finish_backup(w, cx);
        }
        self.nav.scroll.set_offset(Default::default());
        self.nav.clear(w, cx);
        self.show_category(category, cx);
    }

    pub(super) fn results(&self, q: &str, p: Palette, cx: &Context<Self>) -> Div {
        let hits = self.hits(q, cx);
        if hits.is_empty() {
            return div()
                .p(theme::INSET)
                .text_color(p.muted)
                .child(tr("未找到匹配的设置"));
        }
        div().children(hits.into_iter().enumerate().map(|(i, (g, label, key))| {
            div()
                .id(("settings-hit", i))
                .flex()
                .items_center()
                .gap(theme::INSET)
                .p(theme::INSET)
                .cursor_pointer()
                .hover(|d| d.bg(p.hover))
                .border_b_1()
                .border_color(p.border)
                .child(icon(g.category().symbol()))
                .child(div().text_color(p.muted).child(g.category().label()))
                .child(div().flex_1().min_w_0().whitespace_normal().child(label))
                .child(icon("forward"))
                .on_click(cx.listener(move |this, _, w, cx| this.locate(g, key.clone(), w, cx)))
        }))
    }

    pub(super) fn find_key(
        &mut self,
        e: &gpui::KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.zone_key(e, w, cx) {
            return;
        }
        let key = e.keystroke.unparse();
        if self.keys.capturing() || e.is_held {
            return;
        }
        if key == "escape" && self.confirm.is_some() {
            self.confirm = None;
        } else if key == "escape"
            && self.category == Category::Keys
            && self.nav.query(cx).is_empty()
            && !self.nav.key_query(cx).is_empty()
        {
            self.nav
                .keys
                .update(cx, |field, cx| field.set_value("", w, cx));
        } else if key == "escape" && !self.nav.query(cx).is_empty() {
            self.nav
                .input
                .update(cx, |field, cx| field.set_value("", w, cx));
        } else {
            return;
        }
        w.prevent_default();
        cx.stop_propagation();
        cx.notify();
    }

    pub(super) fn show_all_button(&self, cx: &Context<Self>) -> Div {
        div().flex().flex_shrink_0().justify_end().child(
            Button::new("all-settings-on-page")
                .small()
                .outline()
                .label(tr("显示本页全部设置"))
                .on_click(cx.listener(|this, _, w, cx| {
                    if let Some(group) = this.nav.only.take() {
                        if group == Group::Keys {
                            this.nav.modified = false;
                            this.nav
                                .keys
                                .update(cx, |field, cx| field.set_value("", w, cx));
                        }
                        this.nav.scroll.set_offset(Default::default());
                        if group == Group::SystemMenu {
                            this.nav.system_menu_touched = true;
                        }
                        this.nav.expanded.insert(group);
                    }
                    cx.notify();
                })),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_search_finds_visible_controls_and_skips_other_platforms() {
        use Group::*;
        let mut errors = Vec::new();
        for (group, key) in [
            (HomeMain, "首页独占显示"),
            (About, "启动时自动检查更新"),
            (Safety, "删除确认键"),
            (General, "界面缩放"),
            (General, "使用系统图标的扩展名"),
            (Transfer, "后台传输完成通知"),
            (Rename, "慢速双击重命名"),
            (Startup, "恢复其他窗口"),
            (Cache, "清理缩略图缓存"),
            (Results, "独立显示搜索结果"),
            (Keys, "仅看已修改"),
            (Tabs, "竖向"),
            (Schedule, "每天定时"),
        ] {
            for query in [key, tr(key)] {
                let hits = matching_groups(&compact(query));
                if !hits
                    .first()
                    .is_some_and(|hit| hit.group == group && hit.label == tr(key))
                {
                    errors.push(format!("{group:?} missing {query}"));
                }
            }
        }
        for (group, key, enabled) in [
            (Layout, "此电脑独占显示", cfg!(windows)),
            (System, "静默启动到系统托盘", cfg!(windows)),
            (About, "完全自动更新", true),
            (Window, "在标题栏显示完整路径", cfg!(target_os = "macos")),
            (Window, "标题栏显示文件夹图标", cfg!(target_os = "macos")),
            (
                SystemMenu,
                "使用 macOS 原生右键菜单",
                cfg!(target_os = "macos"),
            ),
            (Startup, "显示菜单栏图标", cfg!(target_os = "macos")),
            (System, "默认文件浏览器", cfg!(target_os = "macos")),
            (System, "应用到 macOS", cfg!(target_os = "macos")),
            (
                External,
                "外部目录在新标签页打开",
                cfg!(target_os = "macos"),
            ),
            (
                External,
                "优先复用已打开的标签页",
                cfg!(target_os = "macos"),
            ),
            (Places, "废纸篓", cfg!(target_os = "macos")),
            (Images, "Quick Look", cfg!(target_os = "macos")),
            (General, "隐藏快捷方式扩展名", cfg!(windows)),
            (Window, "任务栏图标", cfg!(windows)),
            (System, "用 Win+E 打开 XFM", cfg!(windows)),
            (System, "应用到 Windows", cfg!(windows)),
            (Transfer, "设备复制和拖出兼容模式", cfg!(windows)),
            (Safety, "外部剪切到本机同盘时确认", cfg!(windows)),
            (SystemMenu, "使用 Windows 原生右键菜单", cfg!(windows)),
            (MenuItems, "固定到主菜单", true),
            (MenuItems, "取消固定", true),
            (MenuItems, "无图标", true),
            (MenuItems, "其他 Windows 操作", cfg!(windows)),
            (MenuItems, "在 Finder 中显示", cfg!(target_os = "macos")),
            (Startup, "显示托盘图标", cfg!(windows)),
            (Places, "此电脑", cfg!(windows)),
        ] {
            if group.hit(&compact(key)).is_some() != enabled {
                errors.push(format!("{group:?} {key} expected visible={enabled}"));
            }
        }
        assert!(errors.is_empty(), "{}", errors.join("\n"));
    }

    #[test]
    fn exact_setting_precedes_substring_in_an_earlier_section() {
        let hits = matching_groups(&compact("隐藏"));
        assert_eq!(hits.first().map(|hit| hit.group), Some(Group::Buttons));
        assert!(
            hits.iter()
                .any(|hit| hit.group == Group::List && !hit.exact)
        );
    }

    #[test]
    fn settings_keep_existing_section_defaults() {
        use Group::*;
        for group in [Places, DevicePreview, Numbers, Pane, Tech] {
            assert!(group.initially_collapsed());
        }
        for group in [General, HomeLayout, Limits, Startup, Safety, System] {
            assert!(!group.initially_collapsed());
        }
    }

    #[test]
    fn settings_discovery_includes_every_page_and_folded_groups() {
        for page in Category::ALL {
            assert!(
                Group::ALL
                    .iter()
                    .any(|g| g.available() && g.category() == *page)
            );
        }
        assert_eq!(
            matching_groups("文件标签").first().map(|h| h.group),
            Some(Group::FileTags)
        );
        assert!(Group::Footer.hit("底栏按钮").is_some());
        assert!(Group::Footer.hit("功能指引").is_some());
        assert!(Group::FileTags.hit("启用文件标签").is_some());
        assert!(Group::Places.hit("文件标签").is_some());
        assert!(Group::View.category() == Category::Headers);
        assert!(Group::FolderView.category() == Category::Headers);
        assert!(Group::FolderView.hit("列头与视图").is_some());
        assert!(Group::FolderView.hit("列头设置").is_some());
        assert!(Group::FolderView.hit("多列排序").is_some());
        assert!(Group::FolderView.hit("文件列表表头菜单").is_some());
        assert!(Group::FolderView.hit("分辨率").is_some());
        assert!(Group::ZipSave.category() == Category::Operations);
        for term in ["压缩包", "zip", "快速保存", "完整校验"] {
            assert!(Group::ZipSave.hit(term).is_some());
        }
        for term in ["代码行号", "十六进制行号", "hex", "bin"] {
            assert!(Group::Numbers.hit(term).is_some());
        }
        assert!(Group::Images.hit("exif").is_some());
        assert!(Group::Limits.hit("网络文件预览").is_some());
        assert!(Group::Startup.category() == Category::Integration);
        assert!(Group::Startup.hit("启动密码").is_some());
        #[cfg(windows)]
        {
            assert!(Group::Cache.hit("磁盘缓存").is_some());
            let mut groups = Group::ALL
                .iter()
                .filter(|g| g.category() == Category::Integration);
            assert_eq!(groups.next(), Some(&Group::System));
            assert!(Group::Storage.category() == Category::Backup);
            assert_eq!(groups.next(), Some(&Group::Startup));
            assert!(Group::Transfer.category() == Category::Operations);
            assert!(Group::Transfer.hit("设备复制").is_some());
            for key in ["配置目录", "便携", "迁移"] {
                assert!(Group::Storage.hit(key).is_some());
            }
        }
        assert!(Group::Results.hit("独立结果").is_some());
        assert!(Group::Pane.hit("预览位置").is_some());
        assert!(Group::HomeMain.hit("关闭首页").is_some());
        assert!(Group::HomeHistory.hit("后缀排除模式").is_some());
        assert!(Group::HomeLayout.category() == Category::Dashboard);
        assert!(Group::HomeLayout.hit("常用目录组合").is_some());
        assert!(Group::HomeHistory.hit("启用最近访问的目录列表").is_some());
        assert!(Group::List.hit("整行").is_some());
        assert!(Group::Photos.hit("照片流").is_some());
        assert!(matches_text("Ctrl + Shift + 1", &compact("ctrl+SHIFT +1")));
        assert!(!matches_text("Ctrl + Shift + 1", &compact("ctrl+2")));
        assert!(!matches_text("Ctrl + Shift + 1", &compact("ctrl+f")));
        assert!(matches_text(
            "Preview pane position",
            &compact("PANE position")
        ));
        assert!(matches_text(
            "プレビューペインの位置",
            &compact("プレビュー位置")
        ));
        assert!(matches_text("獨立顯示搜尋結果", &compact("獨立結果")));
    }
}
