//! 过滤器仅在菜单子进程的 STA 安装一次. 进程级规则不可替换, 变更后必须重新启动宿主.
use std::sync::OnceLock;
use windows::{
    Win32::{
        Foundation::{E_ACCESSDENIED, E_INVALIDARG},
        System::Com::{CoRegisterActivationFilter, IActivationFilter, IActivationFilter_Impl},
    },
    core::{GUID, Result, implement},
};
pub(super) fn id(s: &str) -> Option<u128> {
    let s = s
        .strip_prefix('{')
        .and_then(|s| s.strip_suffix('}'))
        .unwrap_or(s);
    if s.len() != 36
        || !s.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
    {
        return None;
    }
    u128::from_str_radix(&s.replace('-', ""), 16)
        .ok()
        .filter(|v| *v != 0)
}

#[implement(IActivationFilter)]
struct Gate(Vec<u128>, Option<u128>);
pub(super) static DENIED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
impl IActivationFilter_Impl for Gate_Impl {
    fn HandleActivation(&self, _: u32, cls: *const GUID) -> Result<GUID> {
        if cls.is_null() {
            return Err(E_INVALIDARG.into());
        }
        // COM 保证 REFCLSID 在回调期间有效. 回调可能来自多个线程, 只读有序表, 不访问注册表或 UI.
        let cls = unsafe { *cls };
        if self.0.binary_search(&cls.to_u128()).is_ok() {
            if self.1 == Some(cls.to_u128()) {
                DENIED.store(true, std::sync::atomic::Ordering::Relaxed)
            }
            Err(E_ACCESSDENIED.into())
        } else {
            Ok(cls)
        }
    }
}
pub(super) fn install(rules: &[String]) -> Result<()> {
    static ACTIVE: OnceLock<Vec<String>> = OnceLock::new();
    if let Some(active) = ACTIVE.get() {
        return if rules == active {
            Ok(())
        } else {
            Err(E_INVALIDARG.into())
        };
    }
    if !rules.is_empty() {
        let mut ids = rules
            .iter()
            .map(|s| id(s))
            .collect::<Option<Vec<_>>>()
            .ok_or(E_INVALIDARG)?;
        ids.sort_unstable();
        let gate: IActivationFilter = Gate(ids, rules.last().and_then(|s| id(s))).into();
        // 仅限隔离子进程的 STA. 注册接口没有对应的注销 API, 不依赖 COM 增加引用计数.
        // 其他线程直到进程退出都可能回调, 保留唯一的进程级强引用, 不能在函数返回时释放.
        unsafe { CoRegisterActivationFilter(&gate)? };
        std::mem::forget(gate);
    }
    ACTIVE
        .set(rules.to_vec())
        .map_err(|_| windows::core::Error::from(E_INVALIDARG))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_class_and_unrelated_class() {
        let k = id("{5B69A6B4-393B-459C-8EBB-214237A9E7AC}").unwrap();
        assert_eq!(id("5b69a6b4-393b-459c-8ebb-214237a9e7ac"), Some(k));
        for bad in [
            "",
            "AABdzCtx",
            "00000000-0000-0000-0000-000000000000",
            "00000000+1000-0000-0011-000000000001",
        ] {
            assert!(id(bad).is_none())
        }
        let g: IActivationFilter = Gate(vec![k], None).into();
        // 接口和两个局部 GUID 在同步调用期间有效.
        unsafe {
            assert!(g.HandleActivation(0, &GUID::from_u128(k)).is_err());
            assert_eq!(
                g.HandleActivation(0, &GUID::from_u128(k + 1)).unwrap(),
                GUID::from_u128(k + 1)
            );
        }
    }
}
