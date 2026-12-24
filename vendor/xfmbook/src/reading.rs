//! 与容器和绘制框架无关的只读接口. 章节序号按阅读顺序从零开始
use std::{collections::HashMap, ops::Range};

/// 已解析的书内跳转目标
#[derive(Clone, Debug, Default)]
pub struct Target {
    /// 阅读顺序中的章节号
    pub index: usize,
    /// 解码后的锚点, 空串表示开头
    pub fragment: String,
}
/// 按深度优先顺序排列的目录项
#[derive(Clone)]
pub struct Item {
    /// 顶层为零
    pub depth: usize,
    /// 用户可见的标题
    pub label: String,
    /// 分组项可无目标
    pub target: Option<Target>,
}
/// 打开时只需建立索引, 不要求读取所有正文
pub struct Index {
    /// 书名
    pub title: String,
    /// 作者或其他创作者
    pub authors: Vec<String>,
    /// 目录
    pub toc: Vec<Item>,
    /// 正文章节总数
    pub count: usize,
    /// 可选封面目标, 独立封面使用 count
    pub cover: Option<usize>,
}
/// 内容类型由宿主提供, 锚点和链接使用正文 UTF-8 字节位置
pub struct Chapter<D> {
    /// 排版内容, 图像可用对象替换字符占位
    pub doc: D,
    /// 章内位置
    pub anchors: HashMap<String, usize>,
    /// 可点击文本范围
    pub links: Vec<(Range<usize>, Target)>,
    /// 部分资源无法显示时提示
    pub warning: Option<&'static str>,
}
/// 格式适配器. 调用方负责后台调度, 搜索和持久化
pub trait Source<D>: Send + Sync {
    /// 读取一章, 搜索时关闭图片加载但保留相同文本偏移
    fn chapter(&self, index: usize, images: bool) -> Option<Chapter<D>>;
    /// 终止本次会话
    fn cancel(&self);
}
