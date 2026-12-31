use super::{
    Report, TaskControl,
    error::{At, OperationError, Result},
    safety::{CheckedDirectory, optional_stamp, validate_with_rules},
};
use std::{
    collections::{HashMap, HashSet},
    io,
    path::{Path, PathBuf},
};
use xfm_platform::{FileNameRules, FileOps, ObjectKind};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CreateKind {
    Folder,
    File,
}

#[derive(Clone, Debug)]
struct Item {
    line: usize,
    relative: PathBuf,
    kind: CreateKind,
}

/// 由受检的相对路径组成, 父目录总在子项之前
#[derive(Clone, Debug)]
pub struct CreationPlan {
    paths: Vec<Item>,
    kind: CreateKind,
    targets: usize,
    source: String,
}
impl CreationPlan {
    const INITIAL_CASE_SENSITIVE: bool = !cfg!(windows);

    pub fn parse(text: &str, kind: CreateKind) -> io::Result<Self> {
        Self::parse_for_volume(
            text,
            kind,
            FileNameRules::NATIVE,
            Self::INITIAL_CASE_SENSITIVE,
        )
    }

    fn parse_for_volume(
        text: &str,
        kind: CreateKind,
        rules: FileNameRules,
        case_sensitive: bool,
    ) -> io::Result<Self> {
        let invalid = |message: String| io::Error::new(io::ErrorKind::InvalidInput, message);
        if text.len() > 128 * 1024 {
            return Err(invalid(
                xfm_core::tr("输入内容超过 128 KiB, 请分批创建").into(),
            ));
        }
        let mut paths = Vec::new();
        let mut seen = HashSet::new();
        let mut kinds = HashMap::new();
        let mut targets = HashSet::new();
        let mut bytes = 0;
        for (i, line) in text.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let n = i + 1;
            let error = |message: &str| {
                invalid(xfm_core::i18n::render(
                    "第 {n} 行: {message}",
                    &[format!("{}", n), message.to_string()],
                ))
            };
            if line.starts_with(['/', '\\']) || line.as_bytes().get(1) == Some(&b':') {
                return Err(error(xfm_core::tr("请输入相对路径, 不包含盘符或根目录")));
            }
            if kind == CreateKind::File && line.ends_with(['/', '\\']) {
                return Err(error(xfm_core::tr("路径末尾缺少文件名")));
            }
            let mut path = PathBuf::new();
            let line = line.strip_suffix(['/', '\\']).unwrap_or(line);
            let mut parts = line.split(['/', '\\']).enumerate().peekable();
            while let Some((depth, part)) = parts.next() {
                if depth >= 64 {
                    return Err(error(xfm_core::tr("每条路径最多支持 64 层")));
                }
                if matches!(part, "" | "." | "..") {
                    return Err(error(xfm_core::tr("路径不能包含空段, . 或 ..")));
                }
                validate_with_rules(part.as_ref(), rules).map_err(|e| error(&e.to_string()))?;
                if part.encode_utf16().count() > 255 {
                    return Err(error(xfm_core::tr("单个名称过长")));
                }
                path.push(part);
                let item_kind = if parts.peek().is_some() {
                    CreateKind::Folder
                } else {
                    kind
                };
                // 目录可以共用, 同一路径不能同时充当文件和父目录
                let fresh = seen.insert(path.clone());
                if kind == CreateKind::File {
                    let key = if case_sensitive {
                        path.to_string_lossy().into_owned()
                    } else {
                        path.to_string_lossy().to_lowercase()
                    };
                    let (previous, prev_kind) = *kinds.entry(key).or_insert((n, item_kind));
                    if prev_kind != item_kind {
                        return Err(error(&xfm_core::i18n::render(
                            "与第 {previous} 行冲突, 同一路径不能既是文件又是文件夹",
                            &[format!("{}", previous)],
                        )));
                    }
                    if fresh && item_kind == CreateKind::File && previous != n {
                        return Err(error(&xfm_core::i18n::render(
                            "与第 {previous} 行的文件名仅大小写不同",
                            &[format!("{}", previous)],
                        )));
                    }
                }
                if fresh {
                    bytes += path.as_os_str().len();
                    if seen.len() > 4096 || bytes > 4 * 1024 * 1024 {
                        return Err(error(xfm_core::tr("项目数量或路径总长度超限, 请分批创建")));
                    }
                    paths.push(Item {
                        line: n,
                        relative: path.clone(),
                        kind: item_kind,
                    });
                }
            }
            targets.insert(path);
        }
        if paths.is_empty() {
            return Err(invalid(xfm_core::tr("请输入名称或相对路径").into()));
        }
        Ok(Self {
            paths,
            kind,
            targets: targets.len(),
            source: text.to_owned(),
        })
    }
    pub fn targets(&self) -> usize {
        self.targets
    }
    pub fn directories(&self) -> usize {
        self.paths
            .iter()
            .filter(|p| p.kind == CreateKind::Folder)
            .count()
    }
    pub fn kind(&self) -> CreateKind {
        self.kind
    }
    pub fn source(&self) -> &str {
        &self.source
    }
}
fn at_line(mut err: OperationError, line: usize) -> OperationError {
    if !err.is_cancelled() {
        err.reason = io::Error::new(
            err.reason.kind(),
            xfm_core::i18n::render(
                "第 {line} 行: {}",
                &[format!("{}", line), format!("{}", err.reason)],
            ),
        );
    }
    err
}

pub(super) fn run(
    ops: &dyn FileOps,
    parent: &Path,
    plan: CreationPlan,
    control: &TaskControl,
) -> Result<Report> {
    let root = CheckedDirectory::resolve(ops, parent)?;
    // 只有后台任务才能查询目标卷, 写入前按实际名称规则重新检查整批路径
    let rules = ops
        .file_name_rules(&root.path)
        .at(xfm_core::tr("无法识别文件系统"), parent)?;
    let case_sensitive = ops.case_sensitive_names(&root.path);
    let plan = if rules != FileNameRules::NATIVE
        || (plan.kind == CreateKind::File && case_sensitive != CreationPlan::INITIAL_CASE_SENSITIVE)
    {
        CreationPlan::parse_for_volume(&plan.source, plan.kind, rules, case_sensitive)
            .at(xfm_core::tr("无法创建项目"), parent)?
    } else {
        plan
    };
    let mut known = HashMap::new();
    known.insert(PathBuf::new(), root);
    let mut report = Report::default();
    control.update(|p| p.total_files = Some(plan.paths.len() as u64));
    // 先检查整批已有路径, 避免后面的同名文件或链接造成前半批已写入
    let mut existing_files = HashSet::new();
    for Item {
        line,
        relative,
        kind,
    } in &plan.paths
    {
        control.check(relative)?;
        let Some(base) = known.get(relative.parent().unwrap_or(Path::new(""))) else {
            continue;
        };
        let path = base.path.join(relative.file_name().unwrap_or_default());
        if let Some(stamp) = optional_stamp(ops, &path).map_err(|e| at_line(e, *line))? {
            if *kind == CreateKind::File && stamp.kind == ObjectKind::File {
                existing_files.insert(relative.clone());
                continue;
            }
            if stamp.kind != ObjectKind::Directory || *kind == CreateKind::File {
                let reason = if stamp.kind == ObjectKind::File {
                    xfm_core::tr("存在同名文件")
                } else if stamp.kind == ObjectKind::Directory {
                    xfm_core::tr("存在同名文件夹")
                } else {
                    xfm_core::tr("路径包含链接或不支持的项目")
                };
                return Err(at_line(
                    OperationError::at(
                        xfm_core::tr("无法创建项目"),
                        &path,
                        io::Error::new(io::ErrorKind::AlreadyExists, reason),
                    ),
                    *line,
                ));
            }
            let existing = CheckedDirectory::existing(ops, path).map_err(|e| at_line(e, *line))?;
            known.insert(relative.clone(), existing);
        }
    }
    let mut created = super::history::CreatedPaths::default();
    let result = (|| -> Result<()> {
        for Item {
            line,
            relative,
            kind,
        } in plan.paths
        {
            control.check(&relative)?;
            let base = known
                .get(relative.parent().unwrap_or(Path::new("")))
                .ok_or_else(|| super::changed(xfm_core::tr("父目录不可用"), &relative))?;
            let path = base.path.join(relative.file_name().unwrap_or_default());
            control.update(|p| p.current = Some(path.clone()));
            control.check(&path)?;
            // Windows 下保持父目录句柄, 避免检查通过后目录被换成指向别处的链接
            #[cfg(windows)]
            let _guard = ops.guard_directory(&base.path).map_err(|e| {
                at_line(
                    OperationError::at(xfm_core::tr("无法保护父目录"), &base.path, e),
                    line,
                )
            })?;
            base.check(ops).map_err(|e| at_line(e, line))?;
            if kind == CreateKind::File {
                if existing_files.contains(&relative) {
                    control.record_skip(&path, Path::new(""));
                    report.skipped += 1;
                } else {
                    // 预检后若被其他程序抢先创建, 独占创建也不会截断已有内容
                    let file = std::fs::File::create_new(&path).map_err(|e| {
                        at_line(
                            OperationError::at(xfm_core::tr("无法创建文件"), &path, e),
                            line,
                        )
                    })?;
                    created.file(ops, base, &path, &file, 0);
                    report.files += 1;
                }
            } else if let Some(dir) = known.get(&relative) {
                dir.check(ops).map_err(|e| at_line(e, line))?;
                if plan.kind == CreateKind::Folder {
                    control.record_skip(&path, Path::new(""));
                }
                report.skipped += 1;
            } else {
                match std::fs::create_dir(&path) {
                    Ok(()) => {
                        created.directory(ops, base, &path);
                        report.directories += 1
                    }
                    // 同一批不同大小写的名称在不区分大小写的卷上可能指向同一目录
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                        if plan.kind == CreateKind::Folder {
                            control.record_skip(&path, Path::new(""));
                        }
                        report.skipped += 1
                    }
                    Err(e) => {
                        return Err(at_line(
                            OperationError::at(xfm_core::tr("无法创建文件夹"), &path, e),
                            line,
                        ));
                    }
                }
                let created =
                    CheckedDirectory::existing(ops, path).map_err(|e| at_line(e, line))?;
                known.insert(relative, created);
            }
            control.update(|p| p.processed_files += 1);
        }
        Ok(())
    })();
    created.finish(ops, control);
    result?;
    Ok(report)
}
