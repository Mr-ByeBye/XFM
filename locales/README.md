# Add your language to XFM

**English** | [简体中文](README.zh-CN.md) | [繁體中文](README.zh-TW.md)

Start with a few labels. XFM reads a plain JSON file at startup and uses English for missing translations. You can use the installed app without building XFM.

[Try the French sample](examples/fr-FR.json) · [Browse every translation key](en-US.json)

## Translate from English

**You do not need to read Chinese.** Download [en-US.json](en-US.json) and save a copy as `fr-FR.json` for French or `de-DE.json` for German. XFM uses the Chinese text on the left as a fixed identifier. Replace only the English on the right.

| English template | French translation |
| --- | --- |
| `"名称": "Name"` | `"名称": "Nom"` |
| `"文件驿站 {count}": "File Shelf {count}"` | `"文件驿站 {count}": "Panier {count}"` |

Keep placeholders such as `{count}` unchanged and in order. Leave untranslated values in English. Save the entire dictionary as UTF-8 without a BOM. This format needs no wrapper and appears in the language list as **fr-FR**. The smaller example below uses a wrapper to display **Français** instead.

In versions with **Open language folder** and **Create a language pack**, both buttons are under **Settings > Appearance**. Check this section for file names and errors after restarting. Invalid JSON includes a line and column number.

## Try it in three steps

1. Open [fr-FR.json](examples/fr-FR.json) and click **Download raw file** in GitHub's file toolbar. Keep the filename. If you already have a French pack, save the sample as `fr-demo.json` and change its display name.
2. Put the file directly in the **lang** folder of the active profile. Create the folder if needed. Use the table below to locate it.
3. Quit XFM completely, including any tray instance. Reopen it and choose **Settings > Appearance > Language and icons > Language > Français**.

In Details view, the Name column should now read **Nom**. The sample leaves Settings in English so you can switch back easily.

| Profile | Where to put the file |
| --- | --- |
| Windows | **Settings > Integration > Configuration storage > Open folder**, then open `lang` |
| Windows, default local profile | `%LOCALAPPDATA%\XFM\lang` |
| Windows, portable profile | `config\lang` next to `XFM.exe` |
| macOS | `~/Library/Application Support/XFM/lang/` in Finder's **Go > Go to Folder** |
| Custom profile | `lang` under the active `XFM_SESSION_DIR` |

## Make your own pack

Save this as `fr-FR.json` using UTF-8 without a BOM. Change the filename and **name** for your language. Only translate the values on the right inside **strings**.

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

- The filename without `.json` is the language ID. Use 1 to 32 ASCII letters, digits or hyphens. IDs are case-insensitive. XFM reserves `zh-CN`, `zh-TW`, `en-US` and `ja-JP`.
- **name** is the label in Settings. Use 1 to 30 characters without control characters. Give it a recognizable name.
- Keep the Chinese keys exactly as written, including spaces and punctuation. Keep all placeholders such as `{}` and `{count}` in their original order. For example, `Panier {count}` becomes `Panier 3` when the shelf has three items.
- For a full translation, download [en-US.json](en-US.json), rename it and translate the English values. The flat file works as is and uses the filename stem as its display name. To show a friendly name, use the two-field format above with the entire dictionary as the value of **strings**.

## Troubleshooting

**The language is missing.** Check the profile and the lowercase `.json` extension, especially on Windows where extensions may be hidden. Use a regular file in a real directory. Save valid JSON with double quotes, no comments and no trailing commas. Restart after every file change.

**Some text stays in English.** Only matching keys with nonblank string values up to 4096 UTF-8 bytes and no NUL are accepted. At least one must match. When updating, compare your keys with the [template for your version](https://github.com/Mr-ByeBye/XFM/tags) under `locales/en-US.json`. If a number disappears, check the placeholders first.

**Large packs.** XFM inspects up to 64 directory entries and accepts up to 1 MiB per file and 8 MiB in total. Keep backups outside `lang`.

**Switch back or remove a pack.** Choose a built-in language in Settings. Move the custom JSON out of `lang` and restart XFM to remove it from the list.
