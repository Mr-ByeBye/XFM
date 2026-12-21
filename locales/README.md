# Add a language to XFM

1. Copy [en-US.json](en-US.json) to a new UTF-8 file such as `fr-FR.json`. Translate the values. Keep the Chinese keys and all placeholders in their original order.
2. Put it in `config/lang` beside XFM.exe on Windows or `~/Library/Application Support/XFM/lang` on macOS. XFM creates the folder on startup when the profile is writable.
3. Restart XFM after adding or editing a file. Use the dropdown under Settings > Appearance to switch languages immediately.

The filename becomes the language ID. Use up to 32 ASCII letters, digits and hyphens. Built-in IDs are reserved. XFM reads up to 64 directory entries and accepts individual JSON files up to 1 MiB (8 MiB total). Missing translations fall back to English.

For a custom display name and a partial translation, use this format.

```json
{
  "name": "Français",
  "strings": {
    "收藏夹": "Favoris",
    "文件驿站": "Presse-papiers",
    "已选 {count} 项": "{count} éléments sélectionnés"
  }
}
```

![Language dropdown in Settings](../docs/screenshots/languages.png)

## 添加语言

复制 [en-US.json](en-US.json) 并改名, 只翻译右侧的值, 保留中文键和占位符顺序. 也可以按上面的格式只翻译部分内容, 其余使用英语. 放进配置目录的 `lang` 子目录后重启 XFM. 在设置 > 外观与主题下拉菜单中选中语言即可切换. 内置语言不占用这个目录.
