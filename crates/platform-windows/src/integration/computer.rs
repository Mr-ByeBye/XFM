use super::*;

// 仅注册此电脑这一项的静态操作. 不改类的实现, Folder, Drive 或 Win+E
pub(super) const CLASS: &str = r"Software\Classes\CLSID\{20D04FE0-3AEA-1069-A2D8-08002B30309D}";
pub(super) const VERB: &str = "XFM.OpenComputer";
pub(super) const SHELL: &str =
    r"Software\Classes\CLSID\{20D04FE0-3AEA-1069-A2D8-08002B30309D}\shell";
const KEY: &str =
    r"Software\Classes\CLSID\{20D04FE0-3AEA-1069-A2D8-08002B30309D}\shell\XFM.OpenComputer";
pub(super) const COMMAND: &str =
    r"Software\Classes\CLSID\{20D04FE0-3AEA-1069-A2D8-08002B30309D}\shell\XFM.OpenComputer\command";
const LABEL: &str = "用 XFM 查看磁盘";
const CREATED: &str = "XFM.CreatedKeys";
pub(super) fn active(reg: &Registry<'_>, plan: &Plan) -> io::Result<bool> {
    let shell = optional(reg.open(SHELL, false))?;
    let active = value(shell.as_ref(), "")? == Some(Value::from(VERB));
    let invalid = || io::Error::other("此电脑的 XFM 命令路径或默认操作已改变, 已保留系统设置");
    let Some(verb) = optional(reg.open(KEY, false))? else {
        return if active { Err(invalid()) } else { Ok(false) };
    };
    let cmd = optional(reg.open(COMMAND, false))?.ok_or_else(invalid)?;
    if !active
        || value(Some(&verb), "")? != Some(Value::from(LABEL))
        || value(Some(&cmd), "")? != Some(Value::from(plan.computer.as_str()))
        || verb.keys()?.any(|v| v != "command")
        || verb
            .values()?
            .any(|(v, _)| !matches!(v.as_str(), "" | PREV | ABSENT | CREATED))
        || cmd.keys()?.next().is_some()
        || cmd.values()?.any(|(v, _)| !v.is_empty())
    {
        return Err(invalid());
    }
    Ok(true)
}

pub(super) fn set(reg: &Registry<'_>, plan: &Plan, on: bool) -> io::Result<()> {
    if on {
        let has_class = optional(reg.open(CLASS, false))?.is_some();
        let shell = optional(reg.open(SHELL, false))?;
        let old = value(shell.as_ref(), "")?;
        let key = reg.open(KEY, true)?;
        key.set_string("", LABEL)?;
        key.set_u32(
            CREATED,
            if !has_class {
                2
            } else if shell.is_none() {
                1
            } else {
                0
            },
        )?;
        if let Some(v) = old {
            key.set_value(PREV, &v)?;
        } else {
            key.set_u32(ABSENT, 1)?;
        }
        reg.open(COMMAND, true)?.set_string("", &plan.computer)?;
        reg.open(SHELL, true)?.set_string("", VERB)?;
    } else {
        let key = reg.open(KEY, false)?;
        let created = key.get_u32(CREATED)?;
        if created > 2 {
            return Err(io::Error::other("无法确认此电脑的原始设置"));
        }
        let shell = reg.open(SHELL, true)?;
        match (value(Some(&key), PREV)?, value(Some(&key), ABSENT)?) {
            (Some(old), None) => shell.set_value("", &old)?,
            (None, Some(flag)) if flag == Value::from(1u32) => shell.remove_value("")?,
            _ => return Err(io::Error::other("缺少此电脑的原始设置, 操作已取消")),
        }
        drop(key);
        drop(shell);
        reg.remove_key(COMMAND)?;
        reg.remove_key(KEY)?;
        // 仅清理本次接管时由 XFM 建立且仍为空的父键
        for path in [SHELL, CLASS].into_iter().take(created as usize) {
            let parent = reg.open(path, false)?;
            if parent.values()?.next().is_some() || parent.keys()?.next().is_some() {
                break;
            }
            drop(parent);
            reg.remove_key(path)?;
        }
    }
    Ok(())
}
