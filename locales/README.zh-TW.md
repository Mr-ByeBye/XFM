# 為 XFM 新增語言

[English](README.md) | [简体中文](README.zh-CN.md) | **繁體中文**

只要一個 JSON 檔案就能新增語言, 不必編譯 XFM. 可以先翻譯常用項目, 其餘介面會顯示英文

[試用法文範例](examples/fr-FR.json) | [查看完整翻譯範本](en-US.json)

## 直接從英文翻譯

**不必懂中文**. 下載 [英文範本 en-US.json](en-US.json), 製作法文語言包就另存為 `fr-FR.json`, 德文則另存為 `de-DE.json`. 左側中文是 XFM 辨識介面文字的固定鍵, 只需翻譯右側英文

| 英文範本 | 法文翻譯 |
| --- | --- |
| `"名称": "Name"` | `"名称": "Nom"` |
| `"文件驿站 {count}": "File Shelf {count}"` | `"文件驿站 {count}": "Panier {count}"` |

保留 `{count}` 等預留位置及其順序, 尚未翻譯的部分可以保留英文. 將整份檔案儲存為 UTF-8 無 BOM, 不必加上外層結構, 語言選單會顯示 **fr-FR**. 若想顯示 **Français**, 請參考下方含有 `name` 的範例

支援快捷入口的版本可在 **設定 > 外觀與佈景主題** 按 **開啟語言包資料夾** 或 **製作語言包教學**. 重新啟動後若載入失敗, 這裡會列出檔名與原因, JSON 語法錯誤也會標明行與欄

## 先試用法文範例

1. 開啟 [fr-FR.json](examples/fr-FR.json), 按 GitHub 檔案工具列的 **Download raw file** 下載原始檔案. 若已有同名檔案, 請將範例另存為 `fr-demo.json`, 同時修改 `name` 以便區分
2. 依下表找到目前的設定資料夾, 將檔案直接放進 `lang` 子資料夾. 若找不到 `lang`, 可以自行建立
3. 完全結束 XFM, 包括系統匣中的執行個體, 再重新開啟. 前往 **設定 > 外觀與佈景主題 > 語言與圖示 > 介面語言**, 選擇 **Français**

在詳細資料檢視中, "名稱" 欄會顯示 **Nom**, "大小" 欄會顯示 **Taille**. 範例沒有翻譯設定頁, 所以該頁會顯示英文

| 使用方式 | 語言包位置 |
| --- | --- |
| Windows, 不確定目前的設定位置 | 前往 **設定 > 系統集成 > 配置儲存 > 開啟目錄**, 再開啟 `lang` |
| Windows, 預設本機模式 | `%LOCALAPPDATA%\XFM\lang` |
| Windows, 可攜模式 | `XFM.exe` 所在資料夾內的 `config\lang` |
| macOS | 在 Finder 按 `Command + Shift + G`, 輸入 `~/Library/Application Support/XFM/lang/` |
| 自訂設定位置 | `XFM_SESSION_DIR` 指向的資料夾內的 `lang` |

## 製作自己的語言包

將以下內容以 UTF-8 無 BOM 儲存為 `fr-FR.json`. 製作其他語言時, 更改檔名和 `name`, 在 `strings` 裡只翻譯冒號右側的文字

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

- 檔名去掉 `.json` 就是語言 ID. 使用 1 到 32 個英文字母, 數字或連字號, 不區分大小寫. 內建的 `zh-CN`, `zh-TW`, `en-US`, `ja-JP` 無法覆寫
- `name` 是選單中的顯示名稱, 不可空白, 最多 30 個字元, 不含控制字元
- 左側的簡體中文鍵必須完整保留, 包含空格和標點. 右側的 `{}` 和 `{count}` 等預留位置必須維持原本的數量和順序. 例如有 3 個項目時, `Panier {count}` 會顯示為 `Panier 3`
- 要翻譯完整介面, 請下載 [en-US.json](en-US.json), 另存新檔後翻譯右側英文. 直接使用這種格式時, 選單會顯示不含副檔名的檔名. 若要自訂名稱, 把整份字典放入上例的 `strings`

## 疑難排解

**找不到新語言** 確認目前使用的設定資料夾和完整檔名, 避免存成 `fr-FR.json.txt`. 使用小寫 `.json` 和一般檔案及資料夾, 避免符號連結. JSON 使用英文雙引號, 不加註解, 最後一項後面不加逗號. 每次修改後都要重新啟動 XFM

**部分文字仍是英文** 請比對[對應版本](https://github.com/Mr-ByeBye/XFM/tags)的 `locales/en-US.json`. 譯文必須是非空白字串, 不含 NUL, 每條最多 4096 個 UTF-8 位元組. 至少有一條有效翻譯才會顯示這個語言. 若數字消失, 請檢查預留位置

**檔案很多** XFM 最多檢查資料夾內的 64 個項目, 每個檔案不超過 1 MiB, 總共不超過 8 MiB. 備份請放在 `lang` 之外

**還原語言** 在 **Settings > Appearance > Language and icons > Language** 選擇內建語言即可立即切換. 若要從選單移除自訂語言, 將對應的 JSON 檔移出 `lang` 並重新啟動
