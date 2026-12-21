//! 仅比较本机临时样本. 不直接实例化注册表里发现的类, 让 Shell 决定哪些扩展适用于本次查询.
//! 每份过滤规则独占一个受 Job 约束的子进程, 仅枚举根菜单, 不跟踪或执行命令.
use super::*;
use crate::shell_worker::{PROBE, Worker};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    io::{self, ErrorKind},
    os::windows::ffi::{OsStrExt, OsStringExt},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

use windows_registry::CLASSES_ROOT;
use xfm_platform::{MenuExtension, MenuFinding, MenuReport};

const LIMIT: usize = 32;
const SAMPLES: usize = 5;
const DEADLINE: Duration = Duration::from_millis(2500);
const SLOW: u32 = 120;
static SCANNING: AtomicBool = AtomicBool::new(false);
struct Guard;
impl Drop for Guard {
    fn drop(&mut self) {
        SCANNING.store(false, Ordering::Release);
    }
}

fn candidates() -> io::Result<Vec<(String, String)>> {
    let mut classes = vec![
        "*".to_string(),
        "Directory".into(),
        r"Directory\Background".into(),
        "Folder".into(),
        "AllFilesystemObjects".into(),
    ];
    for ext in [".txt", ".zip"] {
        classes.push(ext.into());
        classes.push(format!(r"SystemFileAssociations\{ext}"));
        if let Ok(name) = CLASSES_ROOT.open(ext).and_then(|k| k.get_string("")) {
            classes.push(name)
        }
        if let Ok(name) = windows_registry::CURRENT_USER
            .open(format!(
                r"Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts\{ext}\UserChoice"
            ))
            .and_then(|k| k.get_string("ProgId"))
        {
            classes.push(name)
        }
    }
    let win = std::env::var_os("SystemRoot").ok_or(ErrorKind::NotFound)?;
    let mut items = BTreeMap::new();
    for class in classes {
        let Ok(key) = CLASSES_ROOT.open(format!(r"{class}\shellex\ContextMenuHandlers")) else {
            continue;
        };
        let Ok(names) = key.keys() else { continue };
        for name in names.take(256) {
            let value = key
                .open(&name)
                .and_then(|k| k.get_string(""))
                .unwrap_or_default();
            let Some(id) = filter::id(&value).or_else(|| filter::id(&name)) else {
                continue;
            };
            // Defender 也可能装在 ProgramData 下, 不作为第三方扩展提供屏蔽选项.
            if id == 0x09a47860_11b0_4da5_afa5_26d86198a780 {
                continue;
            }
            let guid = format!("{:?}", windows::core::GUID::from_u128(id));
            let Ok(cls) = CLASSES_ROOT.open(format!(r"CLSID\{{{guid}}}")) else {
                continue;
            };
            let Ok(file) = cls.open("InprocServer32").and_then(|k| k.get_string("")) else {
                continue;
            };
            let path = Path::new(file.trim_matches('"'));
            // 系统目录,相对路径和无法解析的注册项不提供屏蔽建议.
            if !path.is_absolute()
                || path
                    .to_string_lossy()
                    .to_lowercase()
                    .starts_with(&win.to_string_lossy().to_lowercase())
            {
                continue;
            }
            let title = cls
                .get_string("")
                .ok()
                .filter(|s| !s.is_empty() && !s.starts_with('@') && filter::id(s).is_none())
                .or_else(|| (filter::id(&name).is_none()).then(|| name.clone()))
                .unwrap_or_else(|| {
                    path.file_stem()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned()
                });
            let title = match id {
                0x5b69a6b4_393b_459c_8ebb_214237a9e7ac => "Bandizip".into(),
                0x23170f69_40c1_278a_1000_000100020000 => "7-Zip".into(),
                0xb41db860_8ee4_11d2_9906_e49fadc173ca => "WinRAR".into(),
                _ => title,
            };
            items
                .entry(guid)
                .or_insert_with(|| title.chars().filter(|c| !c.is_control()).take(86).collect());
        }
    }
    Ok(items.into_iter().collect())
}
#[derive(Serialize, Deserialize)]
struct Input {
    directory: Vec<u16>,
    sample: usize,
    blocked: Vec<String>,
}
#[derive(Serialize, Deserialize, Default, Clone)]
struct Reading {
    first: u32,
    warm: u32,
    denied: bool,
    labels: Vec<String>,
}

fn query(dir: &Path, paths: &[PathBuf]) -> Result<Vec<String>> {
    let (context, _view) = context_for(HWND::default(), dir, paths)?;
    // 只在刚初始化 OLE 的子进程 STA 上访问菜单. 所有句柄在本次查询结束前释放.
    unsafe {
        let menu = Menu(CreatePopupMenu()?);
        let flags = if paths.len() == 1 {
            CMF_CANRENAME
        } else {
            CMF_NORMAL
        };
        context
            .QueryContextMenu(
                menu.0,
                0,
                FIRST_SHELL,
                LAST_SHELL,
                flags | CMF_ASYNCVERBSTATE,
            )
            .ok()?;
        let mut labels = Vec::new();
        for i in 0..GetMenuItemCount(Some(menu.0)).clamp(0, 128) as u32 {
            let label = catalog::display(&theme::menu_label(menu.0, i));
            if !label.is_empty() {
                labels.push(label.chars().take(128).collect());
            }
        }
        Ok(labels)
    }
}

pub(crate) fn handle(raw: &[u8]) -> io::Result<Vec<u8>> {
    let input: Input = serde_json::from_slice(raw)?;
    let dir = PathBuf::from(std::ffi::OsString::from_wide(&input.directory));
    if !dir.is_absolute() {
        return Err(ErrorKind::InvalidInput.into());
    }
    let names: &[&str] = match input.sample {
        0 => &["Folder"],
        1 => &["Sample.txt"],
        2 => &["Sample.zip"],
        3 => &["Folder", "Sample.txt"],
        4 => &[],
        _ => return Err(ErrorKind::InvalidInput.into()),
    };
    let paths = names.iter().map(|n| dir.join(n)).collect::<Vec<_>>();

    filter::install(&input.blocked)?;
    filter::DENIED.store(false, Ordering::Relaxed);
    let start = Instant::now();
    let labels = query(&dir, &paths)?;
    let first = start.elapsed().as_millis() as u32;
    let start = Instant::now();
    query(&dir, &paths)?;
    let warm = start.elapsed().as_millis() as u32;
    Ok(serde_json::to_vec(&Reading {
        first,
        warm,
        labels,
        denied: filter::DENIED.load(Ordering::Relaxed),
    })?)
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Failure {
    Timeout,
    Other,
}
type Batch = Vec<std::result::Result<Reading, Failure>>;
struct Scan<'a> {
    dir: Vec<u16>,
    cancel: &'a AtomicBool,
    end: Instant,
}
impl Scan<'_> {
    fn batch(&self, blocked: &[String]) -> io::Result<Batch> {
        if self.cancel.load(Ordering::Acquire) {
            return Err(ErrorKind::Interrupted.into());
        }
        if Instant::now() >= self.end {
            return Ok(Vec::new());
        }
        let worker = Worker::start()?;
        let mut batch = Vec::new();
        for sample in 0..SAMPLES {
            if self.cancel.load(Ordering::Acquire) {
                return Err(ErrorKind::Interrupted.into());
            }
            if Instant::now() >= self.end {
                break;
            }

            let mut frame = vec![PROBE];
            serde_json::to_writer(
                &mut frame,
                &Input {
                    directory: self.dir.clone(),
                    sample,
                    blocked: blocked.to_vec(),
                },
            )?;
            let result = worker
                .probe(
                    frame,
                    (Instant::now() + DEADLINE).min(self.end),
                    self.cancel,
                )
                .and_then(|r| Ok(serde_json::from_slice::<Reading>(&r)?));
            match result {
                Ok(r) => batch.push(Ok(r)),
                Err(e) if e.kind() == ErrorKind::Interrupted => return Err(e),
                Err(e) => {
                    batch.push(Err(if e.kind() == ErrorKind::TimedOut {
                        Failure::Timeout
                    } else {
                        Failure::Other
                    }));
                    // 卡死或崩溃不在其他样本上反复加载同一扩展.
                    break;
                }
            }
        }
        Ok(batch)
    }
}

fn compare(base: &Batch, without: &Batch) -> (MenuFinding, Option<u32>, Vec<String>) {
    let mut first = 0;
    let mut warm = 0;
    let mut timeout = false;
    let mut failed = false;
    let mut missing = false;
    let mut seen = false;
    let mut commands = Vec::new();
    for (a, b) in base.iter().zip(without) {
        let Ok(b) = b else {
            missing = true;
            continue;
        };
        if !b.denied {
            continue;
        }
        seen = true;
        match a {
            Err(Failure::Timeout) => timeout = true,
            Err(Failure::Other) => failed = true,
            Ok(a) => {
                first = first.max(a.first.saturating_sub(b.first));
                warm = warm.max(a.warm.saturating_sub(b.warm));
                for label in &a.labels {
                    if !b.labels.contains(label) && !commands.contains(label) && commands.len() < 48
                    {
                        commands.push(label.clone())
                    }
                }
            }
        }
    }
    let finding = if timeout {
        MenuFinding::TimedOut
    } else if failed {
        MenuFinding::Failed
    } else if missing || !seen || base.len() != SAMPLES || without.len() != SAMPLES {
        MenuFinding::Uncertain
    } else if warm >= SLOW {
        MenuFinding::Slow
    } else if first >= SLOW {
        MenuFinding::Cold
    } else {
        MenuFinding::Normal
    };
    let impact = match finding {
        MenuFinding::Normal | MenuFinding::Slow => Some(warm),
        MenuFinding::Cold => Some(first),
        _ => None,
    };
    (finding, impact, commands)
}
fn needs_confirmation(f: MenuFinding) -> bool {
    matches!(
        f,
        MenuFinding::Slow | MenuFinding::Cold | MenuFinding::TimedOut | MenuFinding::Failed
    )
}

pub(crate) fn scan(
    blocked: Vec<String>,
    cancel: &AtomicBool,
    progress: &dyn Fn(usize, usize),
) -> io::Result<MenuReport> {
    if SCANNING.swap(true, Ordering::AcqRel) {
        return Err(ErrorKind::WouldBlock.into());
    }
    let _guard = Guard;
    let mut candidates = candidates()?;
    candidates.retain(|(id, _)| !blocked.contains(id));
    let mut incomplete = candidates.len() > LIMIT;
    candidates.truncate(LIMIT);
    let temp = tempfile::Builder::new().prefix("xfm-menu-").tempdir()?;
    // 多选时压缩工具会把父目录名放进菜单, 用固定样本名避免向用户显示临时目录随机后缀.
    let samples = temp.path().join("Sample");
    std::fs::create_dir(&samples)?;
    let root = samples.as_path();
    std::fs::create_dir(root.join("Folder"))?;
    std::fs::write(root.join("Sample.txt"), b"XFM")?;
    // 一个合法的空 ZIP, 检测只访问临时目录, 不取用户选区.
    let mut zip = [0u8; 22];
    zip[..4].copy_from_slice(b"PK\x05\x06");
    std::fs::write(root.join("Sample.zip"), zip)?;
    let scan = Scan {
        dir: root.as_os_str().encode_wide().collect(),
        cancel,
        end: Instant::now() + Duration::from_secs(45),
    };
    let total = candidates.len() + 1;
    progress(0, total);
    let base = scan.batch(&blocked)?;
    let mut extensions = Vec::new();
    incomplete |= base.len() != SAMPLES || base.iter().any(|s| s.is_err());
    for (index, (id, name)) in candidates.into_iter().enumerate() {
        if Instant::now() >= scan.end {
            incomplete = true;
            break;
        }
        progress(index + 1, total);
        let mut excluded = blocked.clone();
        excluded.push(id.clone());
        let without = scan.batch(&excluded)?;
        let (mut finding, mut impact_ms, mut commands) = compare(&base, &without);
        if needs_confirmation(finding) {
            let second = scan.batch(&blocked)?;
            let check = scan.batch(&excluded)?;
            let (again, impact, labels) = compare(&second, &check);
            commands.retain(|c| labels.contains(c));
            let consistent_failure =
                !matches!(finding, MenuFinding::TimedOut | MenuFinding::Failed)
                    || base.len() == second.len();
            if again != finding || !consistent_failure {
                finding = MenuFinding::Uncertain;
                impact_ms = None
            } else {
                impact_ms = impact_ms.min(impact)
            }
        }
        if without.len() != SAMPLES || without.iter().any(|s| s.is_err()) {
            incomplete = true
        }
        extensions.push(MenuExtension {
            id,
            name,
            commands,
            finding,
            impact_ms,
        });
    }
    extensions.sort_by_key(|r| match r.finding {
        MenuFinding::TimedOut | MenuFinding::Failed => 0,
        MenuFinding::Slow => 1,
        MenuFinding::Cold => 2,
        MenuFinding::Uncertain => 3,
        MenuFinding::Normal => 4,
    });
    let first = base.first().and_then(|r| r.as_ref().ok());
    Ok(MenuReport {
        extensions,
        first_ms: first.map(|r| r.first),
        warm_ms: first.map(|r| r.warm),
        incomplete,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    fn samples(ms: u32, denied: bool) -> Batch {
        (0..SAMPLES)
            .map(|_| {
                Ok(Reading {
                    first: ms,
                    warm: ms,
                    denied,
                    labels: vec!["Copy".into()],
                })
            })
            .collect()
    }
    #[test]
    fn unobserved_class_cannot_be_blamed_for_timing_noise() {
        let base = samples(900, false);
        let excluded = samples(10, false);
        let (finding, impact, commands) = compare(&base, &excluded);
        assert_eq!(finding, MenuFinding::Uncertain);
        assert!(impact.is_none() && commands.is_empty());
    }
    #[test]
    fn distinguishes_first_load_repeated_load_and_timeout() {
        let excluded = samples(50, true);
        let mut base = samples(60, false);
        base[0].as_mut().unwrap().first = 550;
        assert_eq!(compare(&base, &excluded).0, MenuFinding::Cold);
        base[0].as_mut().unwrap().warm = 450;
        let (finding, impact, _) = compare(&base, &excluded);
        assert_eq!((finding, impact), (MenuFinding::Slow, Some(400)));
        base[0] = Err(Failure::Timeout);
        assert!(needs_confirmation(compare(&base, &excluded).0));
        assert_eq!(compare(&base, &excluded).0, MenuFinding::TimedOut);
        assert_eq!(compare(&base, &base).0, MenuFinding::Uncertain);
        base[0] = Err(Failure::Other);
        assert_eq!(compare(&base, &excluded).0, MenuFinding::Failed);
    }
    #[test]
    fn reports_only_lost_commands_without_duplicates() {
        let mut base = samples(20, false);
        for r in base.iter_mut().flatten() {
            r.labels.push("Archive".into())
        }
        let (finding, impact, commands) = compare(&base, &samples(40, true));
        assert_eq!(finding, MenuFinding::Normal);
        assert_eq!(impact, Some(0));
        assert_eq!(commands, ["Archive"]);
    }
    #[test]
    fn cancelled_scan_does_not_issue_queries() {
        let cancel = AtomicBool::new(true);
        let s = Scan {
            dir: vec![],
            cancel: &cancel,
            end: Instant::now() + DEADLINE,
        };
        assert!(matches!(s.batch(&[]),Err(e) if e.kind()==ErrorKind::Interrupted));
    }
}
