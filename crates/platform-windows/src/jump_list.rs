//! 与调用方使用同一可执行文件及隐式任务栏 ID, 固定任务不包含用户的目录或历史
use std::io;
use windows::{
    Win32::{
        Foundation::PROPERTYKEY,
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, StructuredStorage::PROPVARIANT},
        UI::Shell::{
            Common::{IObjectArray, IObjectCollection},
            DestinationList, EnumerableObjectCollection, ICustomDestinationList, IShellLinkW,
            PropertiesSystem::IPropertyStore,
            ShellLink,
        },
    },
    core::{HSTRING, Interface},
};

const TASKS: [&str; 3] = ["home", "computer", "trash"];
const TITLE: PROPERTYKEY = PROPERTYKEY {
    fmtid: windows::core::GUID::from_u128(0xf29f85e0_4ff9_1068_ab91_08002b27b3d9),
    pid: 2,
};

fn tasks(input: &[u8]) -> io::Result<IObjectCollection> {
    let invalid = io::ErrorKind::InvalidInput;
    let labels = std::str::from_utf8(input).map_err(|_| invalid)?;
    let labels: [&str; 3] = labels
        .split('\n')
        .collect::<Vec<_>>()
        .try_into()
        .map_err(|_| invalid)?;
    let exe = HSTRING::from(std::env::current_exe()?.as_os_str());
    // SAFETY: 辅助进程已初始化 OLE. COM 属性和链接均在本 STA 内构建和释放
    unsafe {
        let list: IObjectCollection =
            CoCreateInstance(&EnumerableObjectCollection, None, CLSCTX_INPROC_SERVER)?;
        for (action, label) in TASKS.into_iter().zip(labels) {
            if label.is_empty() || label.len() > 240 || label.chars().any(char::is_control) {
                return Err(invalid.into());
            }
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            link.SetPath(&exe)?;
            link.SetArguments(&HSTRING::from(format!("--xfm-v1 {action}")))?;
            link.SetIconLocation(&exe, 0)?;
            link.SetDescription(&HSTRING::from(label))?;
            let properties: IPropertyStore = link.cast()?;
            properties.SetValue(&TITLE, &PROPVARIANT::from(label))?;
            properties.Commit()?;
            list.AddObject(&link)?;
        }
        Ok(list)
    }
}

pub(super) fn commit(input: &[u8]) -> io::Result<()> {
    let tasks = tasks(input)?;
    // SAFETY: 仅在任务栏辅助进程使用, 不访问用户移除的项目, 失败时放弃本次提交
    unsafe {
        let list: ICustomDestinationList =
            CoCreateInstance(&DestinationList, None, CLSCTX_INPROC_SERVER)?;
        let mut slots = 0;
        let _removed: IObjectArray = list.BeginList(&mut slots)?;
        if let Err(e) = list.AddUserTasks(&tasks).and_then(|_| list.CommitList()) {
            let _ = list.AbortList();
            return Err(e.into());
        }
    }
    Ok(())
}

#[test]
fn native_links_have_only_navigation_arguments() -> windows::core::Result<()> {
    use windows::Win32::System::Ole::{OleInitialize, OleUninitialize};
    // 测试只在内存中检查真实 Shell 链接, 不提交到用户的任务栏
    unsafe {
        OleInitialize(None)?;
        let result = (|| {
            let list = tasks("首页\n此电脑\n回收站".as_bytes()).unwrap();
            assert_eq!(list.GetCount()?, 3);
            for (i, action) in TASKS.iter().enumerate() {
                let link: IShellLinkW = list.GetAt(i as u32)?;
                let mut args = [0; 128];
                link.GetArguments(&mut args)?;
                let args = String::from_utf16_lossy(args.split(|n| *n == 0).next().unwrap());
                assert_eq!(args, format!("--xfm-v1 {action}"));
                assert!(crate::Instance::navigation(&[action.to_string().into()]).is_some());
            }
            Ok(())
        })();
        OleUninitialize();
        result
    }
}
