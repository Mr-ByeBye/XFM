# 给 XFM 添加新语言

[English](README.md) | **简体中文** | [繁體中文](README.zh-TW.md)

一个 JSON 文件就能添加语言, 不用编译 XFM. 可以先翻译自己常用的几项, 其余界面会使用英语

[试用法语示例](examples/fr-FR.json) | [查看完整翻译模板](en-US.json)

## 直接根据英语翻译

**不需要懂中文**. 下载 [英文模板 en-US.json](en-US.json), 制作法语包就另存为 `fr-FR.json`, 德语包就另存为 `de-DE.json`. 左侧中文是 XFM 识别界面文字的固定键, 只需翻译右侧英文

| 英文模板 | 法语翻译 |
| --- | --- |
| `"名称": "Name"` | `"名称": "Nom"` |
| `"文件驿站 {count}": "File Shelf {count}"` | `"文件驿站 {count}": "Panier {count}"` |

保留 `{count}` 等占位符及其顺序, 没翻译的地方可以保留英文. 将整个文件保存为 UTF-8 无 BOM, 不用添加外层结构, 语言列表会显示 **fr-FR**. 如果希望显示 **Français**, 可以使用下方带有 `name` 的示例格式

支持快捷入口的版本可在 **设置 > 外观与主题** 点击 **打开语言包目录** 或 **制作语言包教程**. 重启后若加载失败, 这里会列出文件名和原因, JSON 语法错误还会标明行和列

## 先试一次

1. 打开 [fr-FR.json](examples/fr-FR.json), 点击 GitHub 文件工具栏的 **Download raw file** 下载原文件. 如果已有同名语言包, 请把示例改名为 `fr-demo.json`, 同时修改里面的 `name` 以便区分
2. 按下表找到当前配置目录, 将文件直接放入 `lang` 子目录. 如果没有这个目录, 可以自己新建
3. 完全退出 XFM 后重新打开, 包括退出托盘中运行的实例. 进入 **设置 > 外观与主题 > 语言与图标 > 界面语言**, 选择 **Français**

在详情视图里, "名称" 列头会变成 **Nom**, "大小" 会变成 **Taille**. 示例没有翻译设置页, 看到英文属于正常现象

| 使用方式 | 语言包位置 |
| --- | --- |
| Windows, 不确定使用哪种配置 | 进入 **设置 > 系统集成 > 配置存储 > 打开目录**, 再打开 `lang` |
| Windows, 默认本地用户模式 | `%LOCALAPPDATA%\XFM\lang` |
| Windows, 便携模式 | `XFM.exe` 所在目录下的 `config\lang` |
| macOS | 在 Finder 中按 `Command + Shift + G`, 输入 `~/Library/Application Support/XFM/lang/` |
| 自定义配置目录 | `XFM_SESSION_DIR` 指向的目录下的 `lang` |

## 自己做一份语言包

将下面的示例保存为 `fr-FR.json`, 编码选 UTF-8 无 BOM. 制作其他语言时, 修改文件名和 `name`, 在 `strings` 里只翻译冒号右侧的内容

```json
{
  "name": "Français",
  "strings": {
    "名称": "Nom",
    "大小": "Taille",
    "文件驿站 {count}": "Panier {count}"
  }
}
```

- 文件名去掉 `.json` 就是语言 ID. 使用 1 到 32 个英文字母, 数字或连字符, 不区分大小写. 内置的 `zh-CN`, `zh-TW`, `en-US`, `ja-JP` 不能覆盖
- `name` 是下拉菜单里的显示名称, 不能为空, 最多 30 个字符, 不含控制字符
- 左侧中文键要完整保留, 包括空格和标点. 右侧的 `{}` 和 `{count}` 等占位符也要保持原有数量和顺序. 例如文件驿站有 3 项时, `Panier {count}` 会显示为 `Panier 3`
- 要翻译完整界面, 下载 [en-US.json](en-US.json), 改名后直接翻译右侧英文. 这种平铺格式也能直接使用, 下拉菜单显示不带扩展名的文件名. 想自定义显示名称, 就把完整词典作为上例中 `strings` 的值

## 遇到问题

**列表里找不到新语言** 先检查是否放在当前配置的 `lang` 下, 再确认真实文件名没有变成 `fr-FR.json.txt`. 扩展名用小写 `.json`. 使用普通文件和目录, 不使用符号链接. JSON 使用英文双引号, 不写注释, 最后一项后不加逗号. 每次修改文件后都要重启 XFM

**部分文字还是英文** 对照[对应版本](https://github.com/Mr-ByeBye/XFM/tags)的 `locales/en-US.json` 核对中文键. 译文必须是非空字符串, 不含 NUL, 每条最多 4096 个 UTF-8 字节. 至少有一条有效翻译才会显示这门语言. 如果数字没有显示, 优先检查占位符

**文件很多** XFM 最多检查目录里的 64 个条目, 单个文件不超过 1 MiB, 总计不超过 8 MiB. 建议把备份留在 `lang` 之外

**恢复原语言** 在 **Settings > Appearance > Language and icons > Language** 中选择内置语言即可立即切换. 如果还要从列表移除自制语言, 将对应的 JSON 文件移出 `lang` 并重启
