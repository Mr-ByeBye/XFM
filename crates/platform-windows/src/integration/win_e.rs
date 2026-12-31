use super::*;

// 仅使用当前用户的 Win+E 打开命令. 不改 Explorer 进程或全局按键
const CLASS: &str = r"Software\Classes\CLSID\{52205fd8-5dfb-447d-801a-d0b52f2e83e1}";
const CREATED: &str = "XFM.CreatedKeys";
const DELEGATE: &str = "DelegateExecute";

fn paths() -> [String; 4] {
    [
        "",
        r"\shell",
        r"\shell\opennewwindow",
        r"\shell\opennewwindow\command",
    ]
    .map(|suffix| format!("{CLASS}{suffix}"))
}

pub(super) fn active(reg: &Registry<'_>, plan: &Plan) -> io::Result<(bool, bool)> {
    let Some(key) = optional(reg.open(&paths()[3], false))? else {
        return Ok((false, false));
    };
    let cmd = value(Some(&key), "")?;
    let legacy = cmd == Some(Value::from(plan.computer.as_str()));
    let ours = (legacy || cmd == Some(Value::from(plan.win_e.as_str())))
        && value(Some(&key), DELEGATE)? == Some(Value::from(""))
        && matches!(key.get_u32(CREATED), Ok(1..=4));
    Ok((ours, ours && legacy))
}

// 只在确认应用的事务内替换自有旧命令, 保留撤销时需要的建键计数和其他值
pub(super) fn upgrade(reg: &Registry<'_>, plan: &Plan) -> io::Result<()> {
    if active(reg, plan)? != (true, true) {
        return Err(io::Error::other("Win+E 设置已变化, 请重新读取"));
    }
    reg.open(&paths()[3], true)?.set_string("", &plan.win_e)?;
    Ok(())
}

pub(super) fn set(reg: &Registry<'_>, plan: &Plan, enabled: bool) -> io::Result<()> {
    let paths = paths();
    let command = &paths[3];
    if enabled {
        let mut created = 0;
        for path in paths.iter().rev() {
            if optional(reg.open(path, false))?.is_some() {
                break;
            }
            created += 1;
        }
        if created == 0 {
            return Err(io::Error::other("Win+E 已有自定义命令, 未覆盖"));
        }
        let key = reg.open(command, true)?;
        key.set_string("", &plan.win_e)?;
        key.set_string(DELEGATE, "")?;
        key.set_u32(CREATED, created)?;
    } else {
        // changes 已在同一个事务内核对当前值, 仅移除 XFM 所有的值和新建的空键
        let key = reg.open(command, true)?;
        let created = key.get_u32(CREATED)?;
        for name in ["", DELEGATE, CREATED] {
            key.remove_value(name)?;
        }
        drop(key);
        for path in paths.iter().rev().take(created as usize) {
            let key = reg.open(path, false)?;
            if key.values()?.next().is_some() || key.keys()?.next().is_some() {
                break;
            }
            drop(key);
            reg.remove_key(path)?;
        }
    }
    Ok(())
}

#[cfg(test)]
pub(super) fn test_restore(root: &Key, plan: &Plan) -> io::Result<()> {
    let apply = |edit| changes(Registry::Private(root), plan, edit);
    let off = Integration::default();
    let on = Integration { win_e: true, ..off };
    apply(Some((off, on)))?;
    assert_eq!(apply(None)?, on);
    let legacy = Integration {
        win_e_legacy: true,
        ..on
    };
    {
        let key = root.options().read().write().open(&paths()[3])?;
        assert_eq!(key.get_string("")?, plan.win_e);
        key.set_string("", &plan.computer)?;
        assert_eq!(apply(None)?, legacy);
        key.set_string("", "other-app")?;
        assert!(apply(Some((legacy, on))).is_err());
        assert_eq!(key.get_string("")?, "other-app");
        key.set_string("", &plan.computer)?;
        apply(Some((legacy, on)))?;
        assert_eq!(key.get_string("")?, plan.win_e);
    }
    apply(Some((on, off)))?;
    assert!(optional(root.open(CLASS))?.is_none());
    let key = root.create(&paths()[3])?;
    key.set_string("", "existing")?;
    assert!(apply(Some((off, on))).is_err());
    assert_eq!(key.get_string("")?, "existing");
    Ok(())
}
