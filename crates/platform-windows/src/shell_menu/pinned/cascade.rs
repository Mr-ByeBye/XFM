//! 系统包的级联通过 IExplorerCommand 获取, 不拼装软件命令或参数
//! 只在隔离宿主的 STA 请求该级联. 不缓存选区, 菜单文字或可执行命令
use super::*;
use windows::Win32::{
    Foundation::{E_FAIL, S_FALSE},
    System::Com::CLSCTX_LOCAL_SERVER,
    UI::Shell::{
        ECF_HASSUBCOMMANDS, ECF_ISSEPARATOR, ECF_SEPARATORAFTER, ECF_SEPARATORBEFORE,
        ECF_TOGGLEABLE, ECS_CHECKED, ECS_DISABLED, ECS_HIDDEN, IExplorerCommand, IShellItemArray,
        SHCreateShellItemArrayFromIDLists,
    },
};
use xfm_platform::ShellRow;

const BANDIZIP: GUID = GUID::from_u128(0x0001dead_9bf7_4cfa_8a5c_de8679340001);
const WINRAR: GUID = GUID::from_u128(0xb41db860_64e4_11d2_9906_e49fadc173ca);
const MAX_COMMANDS: usize = 128;

pub(in crate::shell_menu) fn package(source: PinnedHandler, blocked: &[String]) -> Option<GUID> {
    let class = match source {
        PinnedHandler::Bandizip => BANDIZIP,
        PinnedHandler::WinRar => WINRAR,
        _ => return None,
    };
    registered(class, blocked).then_some(class)
}

fn registered(class: GUID, blocked: &[String]) -> bool {
    let name = format!("{{{class:?}}}");
    if blocked
        .iter()
        .any(|s| filter::id(s) == Some(class.to_u128()))
        || !policy_allows(&name)
        || !missing(CLASSES_ROOT.open(format!(r"CLSID\{name}")))
    {
        return false;
    }
    // 只接受已安装的系统包, 不从注册表读取或启动程序路径
    CLASSES_ROOT
        .open(format!(r"PackagedCom\ClassIndex\{name}"))
        .and_then(|key| {
            Ok(key.keys()?.any(|package| {
                (class == BANDIZIP
                    && package.starts_with("BandizipShellext2_")
                    && package.ends_with("__y8jx0atjth7em"))
                    || (class == WINRAR
                        && package.starts_with("WinRAR.ShellExtension_")
                        && package.ends_with("__sy20s7r5kwjec"))
            }))
        })
        .unwrap_or(false)
}

fn title(command: &IExplorerCommand, items: &IShellItemArray) -> Option<String> {
    // GetTitle 返回的字符串由调用方使用 COM 分配器释放, 转换失败时也释放
    unsafe {
        let text = command.GetTitle(items).ok()?;
        if text.is_null() {
            return None;
        }
        let label = text.to_string().ok();
        CoTaskMemFree(Some(text.0.cast()));
        label.filter(|s| !s.trim().is_empty() && s.len() <= 2048)
    }
}

struct Cascade {
    commands: Vec<IExplorerCommand>,
    // Bandizip 7.47 的子命令在 Invoke 时仍访问根命令. 提前释放会返回 RPC_E_SERVERFAULT
    // 字段按声明顺序析构, 让根命令存活到所有子命令释放后, 仅限当前选区和本次弹窗
    _root: IExplorerCommand,
    items: IShellItemArray,
    rows: Vec<ShellRow>,
}

// 本机 Bandizip 7.47 在最后一条之后返回 E_FAIL 和零条, 而非 S_FALSE
// 只在已有命令且未返回对象时接受该结束信号, 其他错误整组交回 Shell
fn finished(
    class: GUID,
    status: windows::core::HRESULT,
    count: u32,
    empty: bool,
    populated: bool,
) -> bool {
    populated && empty && count == 0 && (status == S_FALSE || class == BANDIZIP && status == E_FAIL)
}

fn separator(rows: &mut Vec<ShellRow>) {
    if rows.last().is_some_and(|r| !r.label.is_empty()) {
        rows.push(ShellRow {
            origin: None,
            id: 0,
            label: String::new(),
            verb: String::new(),
            submenu: false,
            enabled: false,
            checked: false,
        })
    }
}

fn read(
    paths: &[PathBuf],
    options: &ShellMenuOptions,
    class: GUID,
    expected: &str,
) -> Option<Cascade> {
    let pidls = paths
        .iter()
        .map(|path| Pidl::parse(path))
        .collect::<Result<Vec<_>>>()
        .ok()?;
    if pidls.is_empty() || pidls.iter().any(|pidl| pidl.0.is_null()) {
        return None;
    }
    let ids = pidls
        .iter()
        .map(|pidl| pidl.0.cast_const())
        .collect::<Vec<_>>();
    // PIDL 保持到数组构造完成. 只激活包注册的进程外接口, 接口始终在宿主 STA 内使用
    unsafe {
        let items = SHCreateShellItemArrayFromIDLists(&ids).ok()?;
        let root: IExplorerCommand = CoCreateInstance(&class, None, CLSCTX_LOCAL_SERVER).ok()?;
        let margins = (ECF_SEPARATORAFTER.0 | ECF_SEPARATORBEFORE.0) as u32;
        if root.GetState(&items, true).ok()? & (ECS_DISABLED.0 | ECS_HIDDEN.0) as u32 != 0
            || root.GetFlags().ok()? & !margins != ECF_HASSUBCOMMANDS.0 as u32
        {
            return None;
        }
        let label = title(&root, &items)?;
        if !xfm_platform::shell_caption(&label).eq_ignore_ascii_case(expected)
            || options
                .hidden_labels
                .contains(&xfm_platform::menu_label_key(&label))
        {
            return None;
        }
        let list = root.EnumSubCommands().ok()?;
        let mut commands = Vec::new();
        let mut rows: Vec<ShellRow> = Vec::new();
        for _ in 0..=MAX_COMMANDS {
            let mut slot = [None];
            let mut count = 0;
            let status = list.Next(&mut slot, Some(&mut count));
            if finished(
                class,
                status,
                count,
                slot[0].is_none(),
                !commands.is_empty(),
            ) {
                rows.pop_if(|r| r.label.is_empty());
                if !rows.iter().any(|r| r.enabled) {
                    return None;
                }
                return Some(Cascade {
                    commands,
                    _root: root,
                    items,
                    rows,
                });
            }
            if status != windows::Win32::Foundation::S_OK || count != 1 {
                return None;
            }
            let command = slot[0].take()?;
            let flags = command.GetFlags().ok()?;
            // 分隔线没有可选动作, 部分扩展也没有给它实现 GetState 和 GetTitle
            if flags & !margins == ECF_ISSEPARATOR.0 as u32 {
                separator(&mut rows);
                continue;
            }
            let state = command.GetState(&items, true).ok()?;
            if state & ECS_HIDDEN.0 as u32 != 0 {
                continue;
            }
            // 多级, 复合命令和提权提示需要 Shell 完整呈现, 不能截断或当成普通命令
            if flags & !(margins | ECF_TOGGLEABLE.0 as u32) != 0 {
                return None;
            }
            let label = title(&command, &items)?;
            if options
                .hidden_labels
                .contains(&xfm_platform::menu_label_key(&label))
            {
                continue;
            }
            if flags & ECF_SEPARATORBEFORE.0 as u32 != 0 {
                separator(&mut rows);
            }
            commands.push(command);
            rows.push(ShellRow {
                origin: None,
                id: commands.len() as u32,
                label,
                verb: String::new(),
                submenu: false,
                enabled: state & ECS_DISABLED.0 as u32 == 0,
                checked: state & ECS_CHECKED.0 as u32 != 0,
            });
            if flags & ECF_SEPARATORAFTER.0 as u32 != 0 {
                separator(&mut rows);
            }
        }
    }
    None
}

pub(in crate::shell_menu) fn show(
    paths: &[PathBuf],
    options: &ShellMenuOptions,
    trace: bool,
    class: GUID,
    expected: &str,
) -> Result<ShellMenuAction> {
    host::stage(trace, host::Stage::Query)?;
    let Some(cascade) = read(paths, options, class, expected) else {
        return Ok(ShellMenuAction::Dismissed);
    };
    host::stage(trace, host::Stage::Reading)?;
    host::stage(trace, host::Stage::Commands)?;
    let enabled = cascade
        .rows
        .iter()
        .filter(|r| r.id != 0)
        .map(|r| r.enabled)
        .collect::<Vec<_>>();
    let choice = host::present(0, cascade.rows)?;
    let index = (choice as usize).wrapping_sub(1);
    let Some(command) = cascade
        .commands
        .get(index)
        .filter(|_| enabled.get(index) == Some(&true))
    else {
        return Ok(ShellMenuAction::Dismissed);
    };
    // 只执行本次枚举中用户选中的对象. 再查一次状态, 通过主进程授权后不再回退或重放
    unsafe {
        if command.GetState(&cascade.items, true)? & (ECS_DISABLED.0 | ECS_HIDDEN.0) as u32 != 0 {
            return Err(windows::Win32::Foundation::E_ABORT.into());
        }
        host::before_invoke()?;
        command.Invoke(&cascade.items, None::<&IBindCtx>)?;
    }
    Ok(ShellMenuAction::Invoked)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn separators_do_not_create_commands_or_shift_selection() {
        let row = |id| ShellRow {
            origin: None,
            id,
            label: "A".into(),
            verb: String::new(),
            enabled: id == 2,
            checked: false,
            submenu: false,
        };
        let mut rows = vec![];
        separator(&mut rows);
        rows.push(row(1));
        separator(&mut rows);
        separator(&mut rows);
        rows.push(row(2));
        assert_eq!(rows.iter().map(|r| r.id).collect::<Vec<_>>(), [1, 0, 2]);
        assert_eq!(
            rows.iter()
                .filter(|r| r.id != 0)
                .map(|r| r.enabled)
                .collect::<Vec<_>>(),
            [false, true]
        );
    }
    #[test]
    fn only_accept_empty_terminal_reads_after_a_real_command() {
        assert!(finished(BANDIZIP, S_FALSE, 0, true, true));
        assert!(finished(BANDIZIP, E_FAIL, 0, true, true));
        assert!(!finished(BANDIZIP, E_FAIL, 1, false, true));
        assert!(!finished(BANDIZIP, E_FAIL, 0, true, false));
        assert!(!finished(
            BANDIZIP,
            windows::Win32::Foundation::E_ACCESSDENIED,
            0,
            true,
            true
        ));
    }

    #[test]
    fn blocked_package_is_never_activated() {
        for class in [BANDIZIP, WINRAR] {
            assert!(!registered(class, &[format!("{{{class:?}}}")]));
        }
        assert!(!finished(WINRAR, E_FAIL, 0, true, true));
    }
}
