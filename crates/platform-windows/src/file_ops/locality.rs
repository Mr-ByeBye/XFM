//! 大量小文件共享目录和工作队列.仅当一组末级缓存包含足够多的独立核心时,
//! 给本批新线程设置 CPU Sets 软偏好.进程,调用线程和其他任务不变.
use std::collections::BTreeMap;
use windows::Win32::System::{
    SystemInformation::{
        CpuSetInformation, GetSystemCpuSetInformation, SYSTEM_CPU_SET_INFORMATION,
    },
    Threading::{
        GetCurrentProcess, GetCurrentThread, GetProcessAffinityMask, GetProcessDefaultCpuSets,
        GetThreadSelectedCpuSets, SetThreadSelectedCpuSets,
    },
};
use xfm_platform::WorkerSetup;

#[derive(Clone, Copy)]
struct Cpu {
    id: u32,
    core: u8,
    cache: u8,
    class: u8,
    flags: u8,
}

fn choose(cpus: &[Cpu], workers: usize) -> Option<Vec<u32>> {
    let class = cpus.first()?.class;
    let mut caches = BTreeMap::<u8, BTreeMap<u8, u32>>::new();
    for cpu in cpus {
        // 混合架构的性能核,能效核分配由系统决定.不使用停用,保留或独占的 CPU.
        if cpu.class != class {
            return None;
        }
        if cpu.flags == 0 {
            caches
                .entry(cpu.cache)
                .or_default()
                .entry(cpu.core)
                .or_insert(cpu.id);
        }
    }
    if caches.len() < 2 {
        return None;
    }
    let group = caches.into_values().max_by_key(BTreeMap::len)?;
    (group.len() >= workers).then(|| group.into_values().collect())
}

fn topology() -> Option<Vec<Cpu>> {
    let mut mask = 0;
    let mut system = 0;
    let mut n = 0;
    // 单处理器组最多 64 项.更大的系统,非默认亲和性和无法查询的拓扑交回系统调度.
    let mut data = [0u64; 512];
    let mut len = 0;
    // SAFETY: 伪句柄在调用期间有效, 缓冲区有 8 字节对齐, 传入真实字节容量.
    unsafe {
        let process = GetCurrentProcess();
        GetProcessAffinityMask(process, &mut mask, &mut system).ok()?;
        if system != mask
            || !GetProcessDefaultCpuSets(process, None, &mut n).as_bool()
            || n != 0
            || !GetThreadSelectedCpuSets(GetCurrentThread(), None, &mut n).as_bool()
            || n != 0
            || !GetSystemCpuSetInformation(
                Some(data.as_mut_ptr().cast()),
                size_of_val(&data) as u32,
                &mut len,
                Some(process),
                None,
            )
            .as_bool()
        {
            return None;
        }
    }
    let mut offset = 0;
    let mut cpus = Vec::new();
    let end = len as usize;
    if end > size_of_val(&data) {
        return None;
    }
    while offset < end {
        if end - offset < size_of::<SYSTEM_CPU_SET_INFORMATION>() {
            return None;
        }
        // SAFETY: 已校验剩余字节数, 每个条目按系统返回的 Size 前进, 不依赖固定步长.
        let entry = unsafe {
            data.as_ptr()
                .byte_add(offset)
                .cast::<SYSTEM_CPU_SET_INFORMATION>()
                .read_unaligned()
        };
        let size = entry.Size as usize;
        if size < size_of::<SYSTEM_CPU_SET_INFORMATION>()
            || size > end - offset
            || entry.Type != CpuSetInformation
        {
            return None;
        }
        // SAFETY: 刚确认条目类型为 CpuSetInformation.
        let cpu = unsafe { entry.Anonymous.CpuSet };
        if cpu.Group != 0 {
            return None;
        }
        cpus.push(Cpu {
            id: cpu.Id,
            core: cpu.CoreIndex,
            cache: cpu.LastLevelCacheIndex,
            class: cpu.EfficiencyClass,
            // SAFETY: AllFlags 是标志联合体的完整字节.
            flags: unsafe { cpu.Anonymous1.AllFlags },
        });
        offset += size;
    }
    Some(cpus)
}

pub(super) fn setup(workers: usize) -> Option<WorkerSetup> {
    let ids = choose(&topology()?, workers)?;
    Some(Box::new(move || {
        // SAFETY: 仅在本批独立工作线程上调用.数组在同步调用中有效, API 拒绝时保留默认调度.
        unsafe {
            let _ = SetThreadSelectedCpuSets(GetCurrentThread(), &ids);
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn cpu(id: u32, core: u8, cache: u8) -> Cpu {
        Cpu {
            id,
            core,
            cache,
            class: 0,
            flags: 0,
        }
    }
    #[test]
    fn only_distinct_available_cores_count() {
        let mut data = [cpu(11, 0, 0), cpu(21, 2, 1), cpu(22, 2, 1), cpu(23, 4, 1)];
        assert_eq!(choose(&data, 2), Some(vec![21, 23]));
        assert_eq!(choose(&data, 3), None);
        assert_eq!(choose(&data[1..], 2), None);
        data[3].flags = 1;
        assert_eq!(choose(&data, 2), None);
        data[3].flags = 0;
        data[0].class = 1;
        assert_eq!(choose(&data, 2), None);
    }
    #[test]
    fn scheduling_is_scoped_to_new_workers() {
        let Some(start) = setup(2) else { return };
        let ids = || {
            let mut n = 0;
            let mut ids = [0; 64];
            // SAFETY: 只读取本线程选择的 ID, 数组足以容纳单组.
            assert!(
                unsafe { GetThreadSelectedCpuSets(GetCurrentThread(), Some(&mut ids), &mut n) }
                    .as_bool()
            );
            ids[..n as usize].to_vec()
        };
        let before = ids();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                start();
                assert!(ids().len() >= 2);
            });
        });
        assert_eq!(ids(), before);
    }
}
