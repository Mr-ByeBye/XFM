use super::*;
use windows::{
    Win32::{
        Foundation::ERROR_CANCELLED,
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree},
        UI::Shell::*,
    },
    core::{HSTRING, Result},
};

pub(super) fn open(owner: HWND, start: Option<&Path>, folders: bool) -> Result<Vec<PathBuf>> {
    // 由持有窗口的 OLE STA 调用. 对话框和 Shell 对象不离开该线程, 返回前复制并释放路径
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        let mut options = dialog.GetOptions()?
            | FOS_ALLOWMULTISELECT
            | FOS_FORCEFILESYSTEM
            | FOS_FILEMUSTEXIST
            | FOS_NOCHANGEDIR
            | FOS_NODEREFERENCELINKS
            | FOS_DONTADDTORECENT;
        if folders {
            options |= FOS_PICKFOLDERS;
        }
        dialog.SetOptions(options)?;
        // 原目录可能已离线, 仍允许使用系统默认位置
        if let Some(start) = start
            && let Ok(dir) = SHCreateItemFromParsingName::<_, _, IShellItem>(
                &HSTRING::from(start.as_os_str()),
                None,
            )
        {
            let _ = dialog.SetFolder(&dir);
        }
        if let Err(err) = dialog.Show(Some(owner)) {
            if err.code() == ERROR_CANCELLED.to_hresult() {
                return Ok(Vec::new());
            }
            return Err(err);
        }
        let items = dialog.GetResults()?;
        let mut paths = Vec::new();
        for i in 0..items.GetCount()? {
            let ptr = items.GetItemAt(i)?.GetDisplayName(SIGDN_FILESYSPATH)?;
            let name = OsString::from_wide(ptr.as_wide());
            CoTaskMemFree(Some(ptr.0.cast()));
            paths.push(PathBuf::from(name));
        }
        Ok(paths)
    }
}
