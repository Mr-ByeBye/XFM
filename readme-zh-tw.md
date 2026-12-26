<p align="center">
  <a href="README.md">English</a> &nbsp; | &nbsp; <a href="readme-zh-cn.md">简体中文</a> &nbsp; | &nbsp; <b>繁體中文</b>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/showcase/hero-tw-dark.png">
    <img src="docs/showcase/hero-tw-light.png" width="100%" alt="XFM - 檔案管理, 隨心所欲">
  </picture>
</p>

<p align="center">
  <strong>為 Windows 和 macOS 打造的原生雙欄檔案管理器</strong><br>
  免費使用, 無廣告, 無需註冊
</p>

<p align="center">
  <a href="https://github.com/Mr-ByeBye/XFM/releases/latest"><img src="docs/showcase/download-tw.png" width="136" alt="下載 XFM"></a>
  &nbsp;
  <a href="https://mr-byebye.github.io/XFM/#try"><img src="docs/showcase/live-tw.png" width="136" alt="線上體驗"></a>
</p>

<p align="center">
  <a href="https://mr-byebye.github.io/XFM/#try">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/showcase/workspace-dark.png">
    <img src="docs/showcase/workspace-light.png" width="100%" alt="XFM 網頁示範, 左欄展開專案資料夾, 右欄瀏覽照片, 檔案驛站暫存了兩個檔案">
  </picture>
  </a>
</p>

[**試試雙欄拖放**](https://mr-byebye.github.io/XFM/#try) - 選取右欄的一張照片, 按 <kbd>空白鍵</kbd> 預覽. 再按一次返回, 將照片拖進左欄的攝影作品資料夾. 示範僅使用範例檔案

## 兩個資料夾, 一個工作區

### <img src="assets/icons/color/dual.svg" width="20" alt=""> 一鍵開啟常用的兩個資料夾

將專案和備份資料夾儲存為首頁組合, 下次一起開啟. 開啟連動瀏覽, 兩欄就能同步進入同名子資料夾, 直接比對檔案差異

### <img src="assets/icons/color/collection.svg" width="20" alt=""> 分散的檔案, 一次整理

從幾個資料夾挑出照片, 文件和壓縮檔, 先放到檔案驛站, 最後一起拖到目的地. 清空驛站會保留原始檔案

### <img src="assets/icons/color/cloud.svg" width="20" alt=""> 本機和雲端並排操作

左邊開啟專案, 右邊連線至伺服器或儲存貯體, 拖放即可傳輸. 支援 WebDAV, SFTP, FTP, FTPS, Amazon S3 和 Cloudflare R2 等相容服務. 可用操作取決於通訊協定和伺服器權限

<details>
<summary><b>查看桌面版截圖</b></summary>

![桌面版雙欄資料夾](docs/screenshots/dual-pane.png)

![首頁的資料夾組合和工作區](docs/screenshots/xfm-2315-home.png)

</details>

<details>
<summary><b>安裝 Windows 或 macOS 版</b></summary>

[**下載最新正式版**](https://github.com/Mr-ByeBye/XFM/releases/latest)

| 平台 | 下載格式 | 安裝方式 |
| --- | --- | --- |
| Windows x64 | ZIP | 完整解壓縮到可寫入的資料夾, 執行 `XFM.exe` |
| macOS (Apple 晶片) | DMG | 開啟磁碟映像檔, 將 XFM 拖到應用程式資料夾. 應用程式使用本機簽章, 尚未經過 Apple 公證 |

介面預設跟隨系統語言. 在 **設定 > 外觀與佈景主題** 中可切換簡體中文, 繁體中文, 英文和日文. 在 **設定 > 關於 XFM** 中可檢查更新

[新增語言包](locales/README.zh-TW.md) | [法語範例](locales/examples/fr-FR.json)

</details>

<details>
<summary><b>從原始碼建置</b></summary>

XFM 使用 Rust 和 GPUI 開發. 請安裝專案指定的 Rust 工具鏈和對應平台的原生建置工具. Windows 需要 Visual Studio C++ 和 CMake 來建置 [libjpeg-turbo](vendor/libjpeg-turbo/README.md). 將 NASM 加入 `PATH` 或將 `NASM` 環境變數指向執行檔可啟用 SIMD. FTP 和 FTPS 使用系統 curl

```sh
cargo build -p xfm --release --locked
```

公開原始碼支援資料夾搜尋. 正式版另含未公開的全磁碟搜尋引擎和索引實作

</details>

---

<p align="center"><a href="https://mr-byebye.github.io/XFM/">官網</a> &nbsp; | &nbsp; <a href="https://mr-byebye.github.io/XFM/#faq">常見問題</a> &nbsp; | &nbsp; <a href="locales/README.zh-TW.md">新增語言包</a></p>

[回報問題](https://github.com/Mr-ByeBye/XFM/issues/new)時請註明 XFM 版本, 作業系統和重現步驟. 請遮蔽螢幕截圖中的個人路徑

先前公開的原始碼繼續適用 [MIT 授權](LICENSE). 第三方元件沿用各自的授權
