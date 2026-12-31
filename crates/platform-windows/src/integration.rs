use std::{io, path::Path, process::Command};
use windows::{
    Win32::{
        Foundation::HANDLE,
        System::Registry::{HKEY, RegDeleteKeyTransactedW},
        UI::Shell::{
            FOLDERID_Windows, SHCNE_ASSOCCHANGED, SHCNF_FLUSHNOWAIT, SHCNF_IDLIST, SHChangeNotify,
        },
    },
    core::HSTRING,
};
use windows_registry::{CURRENT_USER, Key, Transaction, Value};
use xfm_platform::{FolderMode, Integration};

// 不接管整个 Folder. 常规文件夹与此电脑各自保存并恢复其默认操作
mod computer;
mod win_e;
const SHELL: &str = r"Software\Classes\Directory\shell";
const VERB: &str = "XFM.OpenFolder";
const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const LABEL: &str = "用 XFM 打开";
const PREV: &str = "XFM.Previous";
const ABSENT: &str = "XFM.NoPrevious";

pub fn open_in_explorer(path: &Path) -> io::Result<()> {
    let windows = super::known_folder(&FOLDERID_Windows)
        .ok_or_else(|| io::Error::other("找不到 Windows 目录"))?;
    // 直接调用系统文件管理器, 不再调用目录默认操作
    Command::new(windows.join("explorer.exe"))
        .arg(path)
        .spawn()?;
    Ok(())
}

fn optional<T>(result: windows_registry::Result<T>) -> io::Result<Option<T>> {
    match result {
        Ok(v) => Ok(Some(v)),
        Err(e) if matches!(e.code().0 as u32, 0x80070002 | 0x80070003) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

struct Plan {
    menu: String,
    except: String,
    login: String,
    computer: String,
    win_e: String,
}
impl Plan {
    fn new(exe: &str) -> Self {
        Self {
            menu: format!(r#""{exe}" --open "%1""#),
            except: format!(r#""{exe}" --except "%1""#),
            login: format!(r#""{exe}" --login"#),
            computer: format!(r#""{exe}" --this-pc"#),
            win_e: format!(r#""{exe}" --win-e"#),
        }
    }
    fn folders(&self, default: Option<&Value>, command: Option<&Value>) -> io::Result<FolderMode> {
        let active = default == Some(&Value::from(VERB));
        match command {
            None if !active => Ok(FolderMode::Off),
            Some(v)
                if v == &Value::from(self.menu.as_str())
                    || v == &Value::from(self.except.as_str()) =>
            {
                Ok(if !active {
                    FolderMode::Menu
                } else if v == &Value::from(self.except.as_str()) {
                    FolderMode::Except
                } else {
                    FolderMode::Default
                })
            }
            _ => Err(io::Error::other(
                "XFM 目录命令指向其他路径或不完整, 请在原路径更新或先用原程序取消接入",
            )),
        }
    }
}

fn value(key: Option<&Key>, name: &str) -> io::Result<Option<Value>> {
    key.map(|k| optional(k.get_value(name)))
        .transpose()
        .map(Option::flatten)
}

fn verify_verb(verb: &Key, command: &Key) -> io::Result<()> {
    if value(Some(verb), "")? != Some(Value::from(LABEL))
        || verb.keys()?.any(|k| k != "command")
        || verb
            .values()?
            .any(|(k, _)| !matches!(k.as_str(), "" | PREV | ABSENT))
        || command.keys()?.next().is_some()
        || command.values()?.any(|(k, _)| !k.is_empty())
    {
        return Err(io::Error::other("目录命令已被其他程序修改, 已停止操作"));
    }
    Ok(())
}

enum Registry<'a> {
    User(&'a Transaction),
    // 应用私有 hive 不支持 KTM, 仅在独立测试文件上验证键和值的变更
    #[cfg(test)]
    Private(&'a Key),
}
impl Registry<'_> {
    fn open(&self, path: &str, create: bool) -> windows_registry::Result<Key> {
        let mut options = match self {
            Self::User(tx) => {
                let mut options = CURRENT_USER.options();
                options.transaction(tx);
                options
            }
            #[cfg(test)]
            Self::Private(root) => root.options(),
        };
        if create {
            options.write().create();
        }
        options.read().open(path)
    }
    fn remove_key(&self, path: &str) -> io::Result<()> {
        // 仅删除已检查过的本程序叶子键. 句柄和路径在同步调用期间有效, 不递归删除
        let name = HSTRING::from(path);
        unsafe {
            match self {
                Self::User(tx) => RegDeleteKeyTransactedW(
                    HKEY(CURRENT_USER.as_raw()),
                    &name,
                    0,
                    None,
                    HANDLE(tx.as_raw()),
                    None,
                ),
                #[cfg(test)]
                Self::Private(root) => {
                    windows::Win32::System::Registry::RegDeleteKeyW(HKEY(root.as_raw()), &name)
                }
            }
            .ok()?;
        }
        Ok(())
    }
}

fn changes(
    reg: Registry<'_>,
    plan: &Plan,
    edit: Option<(Integration, Integration)>,
) -> io::Result<Integration> {
    let verb_path = format!(r"{SHELL}\{VERB}");
    let command_path = format!(r"{verb_path}\command");
    let read = |path: &str| optional(reg.open(path, false));
    let write = |path: &str| reg.open(path, true);
    let shell = read(SHELL)?;
    let verb = read(&verb_path)?;
    let command = read(&command_path)?;
    let run = read(RUN)?;
    let default = value(shell.as_ref(), "")?;
    if let Some(key) = &verb {
        verify_verb(
            key,
            command
                .as_ref()
                .ok_or_else(|| io::Error::other("XFM 右键命令不完整"))?,
        )?;
    }
    let cmd = value(command.as_ref(), "")?;
    if verb.is_some() && cmd.is_none() {
        return Err(io::Error::other("XFM 右键命令缺少路径"));
    }
    let login = value(run.as_ref(), "XFM")?;
    let (win_e, win_e_legacy) = win_e::active(&reg, plan)?;
    let current = Integration {
        win_e,
        win_e_legacy,
        computer: computer::active(&reg, plan)?,
        folders: plan.folders(default.as_ref(), cmd.as_ref())?,
        login: login == Some(Value::from(plan.login.as_str())),
    };
    let Some((before, next)) = edit else {
        return Ok(current);
    };
    if before != current {
        return Err(io::Error::other("系统设置已变化, 请重新打开系统集成页面"));
    }
    if next.win_e_legacy && (!current.win_e_legacy || !next.win_e) {
        return Err(io::Error::other("Win+E 设置已变化, 请重新读取"));
    }
    if current.win_e != next.win_e {
        win_e::set(&reg, plan, next.win_e)?;
    } else if current.win_e_legacy && !next.win_e_legacy {
        win_e::upgrade(&reg, plan)?;
    }
    if current.computer != next.computer {
        computer::set(&reg, plan, next.computer)?;
    }
    if current.login != next.login {
        if next.login {
            if login.is_some() {
                return Err(io::Error::other("已有同名启动项, 未覆盖"));
            }
            if plan.login.encode_utf16().count() > 260 {
                return Err(io::Error::other("程序路径过长, 无法添加启动项"));
            }
            write(RUN)?.set_string("XFM", &plan.login)?;
        } else {
            write(RUN)?.remove_value("XFM")?;
        }
    }
    if current.folders == next.folders {
        return Ok(next);
    }
    let takes = |mode| matches!(mode, FolderMode::Default | FolderMode::Except);
    let key = write(&verb_path)?;
    if takes(current.folders) && !takes(next.folders) {
        let original = value(Some(&key), PREV)?;
        let absent = value(Some(&key), ABSENT)?;
        match (original, absent) {
            (Some(previous), None) => {
                write(SHELL)?.set_value("", &previous)?;
                key.remove_value(PREV)?;
            }
            (None, Some(mark)) if mark == Value::from(1u32) => {
                write(SHELL)?.remove_value("")?;
                key.remove_value(ABSENT)?;
            }
            _ => return Err(io::Error::other("缺少原始目录设置, 已取消变更")),
        }
    }
    if next.folders == FolderMode::Off {
        drop(key);
        drop(command);
        drop(verb);
        reg.remove_key(&command_path)?;
        reg.remove_key(&verb_path)?;
    } else {
        key.set_string("", LABEL)?;
        write(&command_path)?.set_string(
            "",
            if next.folders == FolderMode::Except {
                &plan.except
            } else {
                &plan.menu
            },
        )?;
        if takes(next.folders) && !takes(current.folders) {
            // 按原始类型和值备份. 用户或其他应用已改过默认项时, 取消接入不回写旧值
            for field in [PREV, ABSENT] {
                if value(Some(&key), field)?.is_some() {
                    key.remove_value(field)?;
                }
            }
            if let Some(old) = default {
                key.set_value(PREV, &old)?
            } else {
                key.set_u32(ABSENT, 1)?
            }
            write(SHELL)?.set_string("", VERB)?;
        }
    }
    Ok(next)
}

pub(super) fn settings(edit: Option<(Integration, Integration)>) -> io::Result<Integration> {
    if edit.is_some() && std::env::var_os("XFM_SESSION_DIR").is_some() {
        return Err(io::Error::other("隔离配置不修改 Windows 系统设置"));
    }
    let exe = std::env::current_exe()?;
    let plan = Plan::new(
        exe.to_str()
            .ok_or_else(|| io::Error::other("程序路径无法用于系统注册"))?,
    );
    let tx = Transaction::new()?;
    let result = changes(Registry::User(&tx), &plan, edit)?;
    if let Some((old, new)) = edit {
        tx.commit()?;
        if old.folders != new.folders
            || old.computer != new.computer
            || old.win_e != new.win_e
            || old.win_e_legacy != new.win_e_legacy
        {
            // 事务成功后异步通知 Shell, 不传递对象指针
            unsafe {
                SHChangeNotify(
                    SHCNE_ASSOCCHANGED,
                    SHCNF_IDLIST | SHCNF_FLUSHNOWAIT,
                    None,
                    None,
                )
            };
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn respects_existing_handlers_and_verifies_executable() {
        let plan = Plan::new(r"D:\中文 路径\XFM.exe");
        let ours = Value::from(VERB);
        let other = Value::from("openindopus");
        let menu = Value::from(plan.menu.as_str());
        let except = Value::from(plan.except.as_str());
        assert_eq!(plan.folders(Some(&other), None).unwrap(), FolderMode::Off);
        assert_eq!(
            plan.folders(Some(&other), Some(&except)).unwrap(),
            FolderMode::Menu
        );
        assert_eq!(
            plan.folders(Some(&ours), Some(&except)).unwrap(),
            FolderMode::Except
        );
        assert_eq!(
            plan.folders(Some(&ours), Some(&menu)).unwrap(),
            FolderMode::Default
        );
        assert!(plan.folders(Some(&ours), None).is_err());
        assert!(plan.folders(None, Some(&other)).is_err());
        assert_eq!(plan.menu, r#""D:\中文 路径\XFM.exe" --open "%1""#);
    }
    #[test]
    fn private_hive_restores_original_and_preserves_conflicts() -> io::Result<()> {
        use windows::Win32::System::Registry::{
            KEY_ALL_ACCESS, REG_PROCESS_APPKEY, RegLoadAppKeyW,
        };
        let tmp = tempfile::tempdir()?;
        let name = HSTRING::from(tmp.path().join("isolated.dat").as_os_str());
        let mut hive = HKEY::default();
        // 私有临时文件只对测试进程可见, 不挂载到当前用户或系统注册表
        let root = unsafe {
            RegLoadAppKeyW(&name, &mut hive, KEY_ALL_ACCESS.0, REG_PROCESS_APPKEY, None).ok()?;
            Key::from_raw(hive.0)
        };
        let plan = Plan::new(r"C:\test app\XFM.exe");
        let apply = |edit| changes(Registry::Private(&root), &plan, edit);
        let off = Integration::default();
        win_e::test_restore(&root, &plan)?;
        let pc = Integration {
            computer: true,
            ..off
        };
        for initial in [None, Some(""), Some("openindopus")] {
            if let Some(v) = initial {
                root.create(computer::SHELL)?.set_string("", v)?;
            }
            apply(Some((off, pc)))?;
            assert_eq!(apply(None)?, pc);
            assert!(optional(root.open(SHELL))?.is_none());
            assert_eq!(root.open(computer::COMMAND)?.get_string("")?, plan.computer);
            assert!(apply(Some((off, pc))).is_err());
            apply(Some((pc, off)))?;
            assert_eq!(apply(None)?, off);
            assert_eq!(
                value(optional(root.open(computer::SHELL))?.as_ref(), "")?,
                initial.map(Value::from)
            );
            if initial.is_none() {
                assert!(optional(root.open(computer::CLASS))?.is_none());
            }
        }
        apply(Some((off, pc)))?;
        root.create(computer::SHELL)?
            .set_string("", "someone-else")?;
        assert!(apply(Some((pc, off))).is_err());
        assert_eq!(root.open(computer::SHELL)?.get_string("")?, "someone-else");
        root.create(computer::SHELL)?
            .set_string("", computer::VERB)?;
        apply(Some((pc, off)))?;
        let menu = Integration {
            computer: false,
            win_e: false,
            win_e_legacy: false,
            folders: FolderMode::Menu,
            login: true,
        };
        let default = Integration {
            computer: false,
            win_e: false,
            win_e_legacy: false,
            folders: FolderMode::Default,
            login: true,
        };
        let except = Integration {
            computer: false,
            win_e: false,
            win_e_legacy: false,
            folders: FolderMode::Except,
            login: false,
        };
        assert_eq!(apply(None)?, off);
        for initial in [None, Some(""), Some("openindopus")] {
            if let Some(value) = initial {
                root.create(SHELL)?.set_string("", value)?;
            }
            for pair in [
                (off, menu),
                (menu, default),
                (default, except),
                (except, off),
            ] {
                apply(Some(pair))?;
                assert_eq!(apply(None)?, pair.1);
            }
            assert_eq!(
                value(Some(&root.open(SHELL)?), "")?,
                initial.map(Value::from)
            );
            assert!(value(Some(&root.open(RUN)?), "XFM")?.is_none());
            assert!(optional(root.open(format!(r"{SHELL}\{VERB}")))?.is_none());
        }
        apply(Some((off, default)))?;
        root.create(SHELL)?.set_string("", "other")?;
        assert!(apply(Some((default, off))).is_err());
        apply(Some((menu, off)))?;
        assert_eq!(root.open(SHELL)?.get_string("")?, "other");
        root.create(RUN)?.set_string("XFM", "another app")?;
        assert!(apply(Some((off, default))).is_err());
        assert_eq!(root.open(RUN)?.get_string("XFM")?, "another app");
        assert_eq!(apply(None)?, off);
        Ok(())
    }
}
