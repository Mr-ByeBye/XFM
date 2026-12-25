# XFM

[English](README.md) · [简体中文](readme-zh-cn.md) · 繁體中文

打發時間做的一款檔案管理器, 支援 Windows x64 和搭載 M 系列晶片的 Mac. 使用 Rust 和 GPUI 開發.

[官方網站](https://mr-byebye.github.io/XFM/) · [線上體驗](https://mr-byebye.github.io/XFM/#try) · [下載 XFM](https://github.com/Mr-ByeBye/XFM/releases) · [回報問題](https://github.com/Mr-ByeBye/XFM/issues)

[**v2026122512 - 更新內容**](https://github.com/Mr-ByeBye/XFM/releases/tag/v2026122512) - 透過 FTP 和 FTPS 上傳和管理檔案, 批次設定 FTP, FTPS 和 SFTP 檔案權限

![XFM Home](docs/screenshots/xfm-2315-home.png)

- 支援單欄、左右雙欄和上下雙欄. 用工作區儲存分頁和配置, 按快速鍵切換.
- 依檔名搜尋, 在目前的資料夾快速篩選, 按空白鍵預覽檔案和資料夾.
- 把檔案驛站當作暫時的剪貼簿, 存放檔案、文字和圖片. 清空驛站會保留原始檔案.
- 支援傳輸佇列、批次重新命名、內建終端機和排程備份設定.

## 開始使用

Windows 版解壓縮到可寫入的資料夾後執行 `XFM.exe`. Mac 版開啟 DMG, 將 XFM 拖到應用程式資料夾. Mac 版僅使用本機簽章, 尚未經過 Apple 公證.

介面預設跟隨系統. 在 **設定 > 外觀與佈景主題** 下拉選單中選擇簡體中文、繁體中文、英文或日文, 切換立即生效.

在 **設定 > 關於 XFM** 檢查更新. 下載後自動核對 GitHub 提供的 SHA-256. Windows 版確認後下次啟動更新. Mac 版請結束 XFM, 從驗證後的 DMG 拖入取代.

![深色佈景主題和線條圖示](docs/screenshots/dark.png)

## 下載與回報

請在 [Releases](https://github.com/Mr-ByeBye/XFM/releases) 下載完整的 Windows x64 ZIP 或 macOS ARM64 DMG

[回報問題](https://github.com/Mr-ByeBye/XFM/issues/new)時請註明 XFM 版本, 作業系統和重現步驟. 截圖前請遮蔽個人路徑.

## 從原始碼建置

Windows x64 使用 Visual Studio C++ 和 CMake 建置 [libjpeg-turbo](vendor/libjpeg-turbo/README.md). 將 NASM 加入 PATH 或將 NASM 環境變數指向執行檔可啟用 SIMD. FTP 和 FTPS 使用系統 curl

使用專案指定的 Rust 工具鏈和對應平台的原生建置工具, 執行 `cargo build -p xfm --release --locked`. 公開原始碼支援資料夾搜尋. 全磁碟搜尋引擎和索引實作保留在私人儲存庫, 發布的程式包含完整搜尋功能

先前公開的原始碼繼續適用 [MIT 授權](LICENSE). 第三方元件沿用各自的授權.
