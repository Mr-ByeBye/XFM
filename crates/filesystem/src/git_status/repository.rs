use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SyncState {
    NoCommits,
    Detached,
    NoUpstream,
    Unknown,
    Counts { ahead: u64, behind: u64 },
}

#[derive(Clone, Debug)]
pub struct Repository {
    pub branch: String,
    pub upstream: Option<String>,
    pub sync: SyncState,
}

// 只接受本地分支和远程跟踪引用. 路径来自外部仓库, 不能直接拼接到 .git 下
fn valid_ref(name: &str) -> bool {
    (name.starts_with("refs/heads/") || name.starts_with("refs/remotes/"))
        && !name.contains(['\\', ':', '*', '?', '[', '~', '^'])
        && !name.contains("..")
        && !name.contains("@{")
        && !name.bytes().any(|b| b <= b' ' || b == 127)
        && name.split('/').all(|p| {
            !p.is_empty()
                && !p.starts_with('.')
                && !p.ends_with(['.', ' '])
                && !p.ends_with(".lock")
        })
}

fn oid(value: &str) -> io::Result<String> {
    let value = value.trim();
    if matches!(value.len(), 40 | 64) && value.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(value.to_ascii_lowercase())
    } else {
        Err(InvalidData.into())
    }
}

fn resolve(
    api: &dyn Platform,
    git: &Path,
    name: &str,
    watch: &mut Watch,
) -> io::Result<Option<String>> {
    if !valid_ref(name) {
        return Err(InvalidData.into());
    }
    let path = git.join(name);
    watch.add(&path);
    if path.try_exists()? {
        let data = read(api, &path, 4096)?;
        return oid(std::str::from_utf8(&data).map_err(|_| InvalidData)?).map(Some);
    }
    let packed = git.join("packed-refs");
    if packed.try_exists()? {
        let refs = read(api, &packed, 4 << 20)?;
        for row in refs.split(|&b| b == b'\n') {
            if let Ok(line) = std::str::from_utf8(row)
                && let Some((hash, key)) = line.trim().split_once(' ')
                && key == name
            {
                return oid(hash).map(Some);
            }
        }
    }
    Ok(None)
}

pub(super) fn head(
    api: &dyn Platform,
    git: &Path,
    watch: &mut Watch,
) -> io::Result<(Repository, Option<String>)> {
    let bytes = read(api, &git.join("HEAD"), 4096)?;
    let line = std::str::from_utf8(&bytes).map_err(|_| InvalidData)?.trim();
    let (branch, tip, sync) = if let Some(name) = line.strip_prefix("ref: ") {
        let branch = name.strip_prefix("refs/heads/").ok_or(Unsupported)?;
        let tip = resolve(api, git, name, watch)?;
        let sync = if tip.is_some() {
            SyncState::Unknown
        } else {
            SyncState::NoCommits
        };
        (branch.to_owned(), tip, sync)
    } else {
        let id = oid(line)?;
        (id[..8].to_owned(), Some(id), SyncState::Detached)
    };
    Ok((
        Repository {
            branch,
            upstream: None,
            sync,
        },
        tip,
    ))
}

// 由 Git 解析引号和转义. 不读取 include 指向的文件, 不推测 origin 或默认分支
fn tracking_ref(data: &[u8], branch: &str) -> io::Result<Option<String>> {
    let mut keys = HashMap::<&str, Vec<&str>>::new();
    for part in data.split(|&b| b == 0).filter(|v| !v.is_empty()) {
        let (key, value) = std::str::from_utf8(part)
            .map_err(|_| InvalidData)?
            .split_once('\n')
            .ok_or(InvalidData)?;
        if key.starts_with("include.")
            || key.starts_with("includeif.")
            || key == "extensions.worktreeconfig"
        {
            return Err(Unsupported.into());
        }
        keys.entry(key).or_default().push(value);
    }
    let remote = keys.get(format!("branch.{branch}.remote").as_str());
    let merge = keys.get(format!("branch.{branch}.merge").as_str());
    let (Some(remote), Some(merge)) = (remote, merge) else {
        return Ok(None);
    };
    let ([remote], [merge]) = (remote.as_slice(), merge.as_slice()) else {
        return Err(Unsupported.into());
    };
    if *remote == "." || !merge.starts_with("refs/heads/") || !valid_ref(merge) {
        return Err(Unsupported.into());
    }
    let fetch = keys
        .get(format!("remote.{remote}.fetch").as_str())
        .ok_or(Unsupported)?;
    let mut dest = None;
    for spec in fetch {
        let spec = spec.strip_prefix('+').unwrap_or(spec);
        if spec.starts_with('^') {
            return Err(Unsupported.into());
        }
        let Some((src, dst)) = spec.split_once(':') else {
            continue;
        };
        let target = if let Some((prefix, suffix)) = src.split_once('*') {
            let Some(rest) = merge
                .strip_prefix(prefix)
                .and_then(|s| s.strip_suffix(suffix))
            else {
                continue;
            };
            if !dst.contains('*') {
                return Err(InvalidData.into());
            }
            dst.replacen('*', rest, 1)
        } else if src == *merge {
            dst.to_owned()
        } else {
            continue;
        };
        if !target.starts_with("refs/remotes/") || !valid_ref(&target) || dest.is_some() {
            return Err(Unsupported.into());
        }
        dest = Some(target);
    }
    dest.map(Some).ok_or_else(|| Unsupported.into())
}

pub(super) fn compare(
    ctx: &Context<'_>,
    info: &mut Repository,
    tip: &str,
    watch: &mut Watch,
) -> io::Result<Option<String>> {
    let (file, _) = crate::preview::local_text(ctx.api, &ctx.git.join("config"))?;
    if file.metadata()?.len() > 1 << 20 {
        return Err(InvalidData.into());
    }
    // 只提取跟踪关系, 不把仓库的配置加载到执行状态或比较的进程中
    let config = run(ctx.command().stdin(file).args([
        "config", "--file", "-", "--no-includes", "-z", "--get-regexp",
        r"^(core\.repositoryformatversion|branch\..*\.(remote|merge)|remote\..*\.fetch|include\.path|includeif\..*\.path|extensions\.worktreeconfig)$",
    ]), ctx.stop)?;
    let Some(name) = tracking_ref(&config, &info.branch)? else {
        info.sync = SyncState::NoUpstream;
        return Ok(None);
    };
    info.upstream = name.strip_prefix("refs/remotes/").map(str::to_owned);
    let upstream = resolve(ctx.api, ctx.git, &name, watch)?.ok_or(Unsupported)?;
    let (ahead, behind) = if upstream == tip {
        (0, 0)
    } else {
        // 浅克隆的历史边界不完整, 不猜测提交距离
        if ctx.git.join("shallow").try_exists()? {
            return Err(Unsupported.into());
        }
        let counts = run(
            ctx.command().args([
                "rev-list",
                "--count",
                "--left-right",
                &format!("{tip}...{upstream}"),
                "--",
            ]),
            ctx.stop,
        )?;
        let raw = std::str::from_utf8(&counts).map_err(|_| InvalidData)?;
        let (a, b) = raw.trim().split_once('\t').ok_or(InvalidData)?;
        (
            a.parse().map_err(|_| InvalidData)?,
            b.parse().map_err(|_| InvalidData)?,
        )
    };
    info.sync = SyncState::Counts { ahead, behind };
    Ok((ahead > 0).then_some(upstream))
}

#[test]
fn tracking_uses_configured_fetch_mapping_not_a_branch_guess() {
    let bytes = b"branch.dev.remote\nteam\0branch.dev.merge\nrefs/heads/release/current\0remote.team.fetch\n+refs/heads/release/*:refs/remotes/team/local/*\0";
    assert_eq!(
        tracking_ref(bytes, "dev").unwrap().as_deref(),
        Some("refs/remotes/team/local/current")
    );
    assert_eq!(tracking_ref(bytes, "main").unwrap(), None);
    for bad in [
        "refs/remotes/../bad",
        "refs/heads/c:bad",
        "refs/remotes/a\\b",
        "refs/heads/m\nn",
    ] {
        assert!(!valid_ref(bad));
    }
    assert!(tracking_ref(b"include.path\nextra\0", "dev").is_err());
}
