//! 本地读取分支记录, 按列请求工作区状态. 隔离本地配置和索引, 防止浏览下载的仓库触发过滤器或钩子
use io::ErrorKind::{Interrupted, InvalidData, Unsupported};
use std::{
    collections::HashMap,
    ffi::OsString,
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};
use xfm_platform::{Platform, PreviewAccess};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum State {
    Ignored,
    Clean,
    Outgoing,
    Untracked,
    Added,
    Modified,
    Deleted,
    Conflict,
}
impl State {
    pub fn label(self) -> &'static str {
        xfm_core::tr(match self {
            Self::Conflict => "冲突",
            Self::Modified => "已修改",
            Self::Untracked => "未跟踪",
            Self::Added => "已新增",
            Self::Clean => "未修改",
            Self::Ignored => "已忽略",
            Self::Outgoing => "待推送",
            Self::Deleted => "已删除",
        })
    }
}
pub type Status = HashMap<OsString, State>;

type Ignored = std::collections::HashSet<PathBuf>;
fn parse(data: &[u8], prefix: &Path) -> io::Result<(Status, bool, Ignored)> {
    let mut ignored = Ignored::new();
    let mut ret = Status::new();
    let mut collapsed = false;
    for record in data.split(|&b| b == 0).filter(|r| !r.is_empty()) {
        if record.len() < 4 || record[2] != b' ' {
            return Err(InvalidData.into());
        }
        let code = &record[..2];
        let state = match code {
            b"!!" => State::Ignored,
            b"??" => State::Untracked,
            b"UU" | b"AA" | b"DD" | b"AU" | b"UA" | b"DU" | b"UD" => State::Conflict,
            _ if code.contains(&b'D') => State::Deleted,
            _ if code.contains(&b'A') => State::Added,
            _ if code.contains(&b'M') || code.contains(&b'T') => State::Modified,
            _ => continue,
        };
        if matches!(state, State::Ignored | State::Untracked)
            && prefix.starts_with(git_path(&record[3..])?)
        {
            collapsed = true;
        } else {
            if state == State::Ignored
                && record.ends_with(b"/")
                && record.len() <= 1024
                && ignored.len() < 1024
                && let Ok(path) = git_path(&record[3..])?.strip_prefix(prefix)
                && !path.as_os_str().is_empty()
            {
                ignored.insert(path.to_path_buf());
            }
            add(&mut ret, &record[3..], prefix, state)?;
        }
    }
    Ok((ret, collapsed, ignored))
}

fn merge_paths(ret: &mut Status, data: &[u8], prefix: &Path, state: State) -> io::Result<()> {
    for bytes in data.split(|&b| b == 0).filter(|p| !p.is_empty()) {
        add(ret, bytes, prefix, state)?;
    }
    Ok(())
}

fn git_path(bytes: &[u8]) -> io::Result<&Path> {
    #[cfg(unix)]
    let path = {
        use std::os::unix::ffi::OsStrExt;
        Path::new(std::ffi::OsStr::from_bytes(bytes))
    };
    #[cfg(windows)]
    let path = Path::new(std::str::from_utf8(bytes).map_err(|_| InvalidData)?);
    Ok(path)
}
fn add(ret: &mut Status, bytes: &[u8], prefix: &Path, state: State) -> io::Result<()> {
    if let Ok(rest) = git_path(bytes)?.strip_prefix(prefix)
        && let Some(std::path::Component::Normal(name)) = rest.components().next()
    {
        if let Some(old) = ret.get_mut(name) {
            *old = state.max(*old);
        } else {
            ret.insert(name.to_owned(), state);
        }
    }
    Ok(())
}
mod cache;
#[cfg(target_os = "macos")]
mod mac_events;
pub use cache::Cache;

#[cfg(windows)]
pub fn local_git(api: &dyn Platform, path: &Path) -> bool {
    use std::path::{Component, Prefix};
    let mut parts = path.components();
    matches!(parts.next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)))
        && parts.next() == Some(Component::RootDir)
        && parts.all(|p| matches!(p, Component::Normal(s) if !s.to_string_lossy().contains(':')))
        && path
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case("git.exe"))
        && api.preview_summary_access(path) == PreviewAccess::Local
        && path.is_file()
}

#[cfg(windows)]
pub fn executable(api: &dyn Platform) -> Option<PathBuf> {
    if let Some(git) = api.registered_git_executable() {
        return Some(git);
    }
    let programs = std::env::var_os("ProgramFiles").map(PathBuf::from)?;
    let mut binaries = vec![programs.join("Git/cmd/git.exe")];
    if let Some(apps) = std::env::var_os("LOCALAPPDATA") {
        binaries.push(PathBuf::from(apps).join("Programs/Git/cmd/git.exe"));
    }
    if let Some(path) = std::env::var_os("PATH") {
        binaries.extend(
            std::env::split_paths(&path)
                .filter(|p| {
                    p.starts_with(&programs)
                        && p.file_name().is_some_and(|n| n == "cmd" || n == "bin")
                })
                .map(|p| p.join("git.exe")),
        );
    }
    binaries.into_iter().find(|p| local_git(api, p))
}

// 只对用户明确选中的本机程序做版本检查, 在独立空目录中运行
pub fn validate_executable(api: &dyn Platform, path: &Path) -> io::Result<()> {
    if !local_git(api, path) {
        return Err(Unsupported.into());
    }
    let dir = tempfile::tempdir()?;
    let mut cmd = Command::new(path);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut cmd, 0x08000000);
    cmd.env_clear()
        .current_dir(dir.path())
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if let Some(root) = std::env::var_os("SystemRoot") {
        cmd.env("SystemRoot", root);
    }
    if !run(&mut cmd, &|| false)?.starts_with(b"git version ") {
        return Err(InvalidData.into());
    }
    Ok(())
}
#[cfg(target_os = "macos")]
pub fn local_git(api: &dyn Platform, path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    // Homebrew 的 bin/git 通常为链接. 检查实际程序, 跳过可能触发开发工具安装的系统占位程序
    path.is_absolute()
        && path.file_name().is_some_and(|name| name == "git")
        && path != Path::new("/usr/bin/git")
        && path
            .parent()
            .is_some_and(|dir| api.preview_summary_access(dir) == PreviewAccess::Local)
        && fs::canonicalize(path).is_ok_and(|real| {
            real != Path::new("/usr/bin/git")
                && api.preview_summary_access(&real) == PreviewAccess::Local
                && fs::metadata(real)
                    .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
}
#[cfg(target_os = "macos")]
pub fn executable(api: &dyn Platform) -> Option<PathBuf> {
    [
        "/opt/homebrew/bin/git",
        "/usr/local/bin/git",
        "/Library/Developer/CommandLineTools/usr/bin/git",
        "/Applications/Xcode.app/Contents/Developer/usr/bin/git",
    ]
    .iter()
    .map(PathBuf::from)
    .find(|p| local_git(api, p))
}
fn read(api: &dyn Platform, path: &Path, max: usize) -> io::Result<Vec<u8>> {
    if api.preview_summary_access(path) != PreviewAccess::Local {
        return Err(Unsupported.into());
    }
    crate::preview::read_preview(api, path, max, || false)
}

mod repository;
pub use repository::{Repository, SyncState};

// 外部提交和推送可能只更新 .git 内部的文件, 不会改变当前列表快照
#[derive(Default, Clone)]
pub struct Watch(Vec<(PathBuf, Option<std::time::SystemTime>)>);
impl Watch {
    fn stamp(path: &Path) -> Option<std::time::SystemTime> {
        fs::symlink_metadata(path).ok()?.modified().ok()
    }
    fn add(&mut self, path: &Path) {
        self.0.push((path.to_owned(), Self::stamp(path)));
    }
    pub fn changed(&self) -> bool {
        self.0.iter().any(|(p, stamp)| Self::stamp(p) != *stamp)
    }
}
pub struct Report {
    pub row_version: Arc<()>,
    ignored: Ignored,
    pub states: io::Result<Status>,
    pub repository: Repository,
    pub watch: Watch,
    work: Watch,
    base: Option<Arc<Status>>,
    tip: Option<String>,
}

struct Context<'a> {
    api: &'a dyn Platform,
    git: &'a Path,
    temp: &'a Path,
    root: &'a Path,
    exe: &'a Path,
    stop: &'a (dyn Fn() -> bool + Sync),
}
// Git 会复核与索引同一时间写入的文件. 若副本使用当前时间, 跨秒后可能漏掉等长改写
// 只校正私有副本的时间, 不触碰仓库的索引. 时间在读取前取得, 并发替换时取较早的边界
fn copy_index(api: &dyn Platform, source: &Path, target: &Path) -> io::Result<()> {
    use std::io::Write;
    let modified = fs::symlink_metadata(source)?.modified()?;
    let data = read(api, source, 64 << 20)?;
    let mut file = fs::File::create_new(target)?;
    file.write_all(&data)?;
    file.set_modified(modified)
}

impl Context<'_> {
    fn command(&self) -> Command {
        let mut command = Command::new(self.exe);
        command
            .current_dir(self.temp)
            .env_clear()
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", self.temp.join("no-config"))
            .env("GIT_NO_LAZY_FETCH", "1")
            .env("GIT_ALLOW_PROTOCOL", "")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_OBJECT_DIRECTORY", self.git.join("objects"))
            .env("GIT_DIR", self.temp)
            .env("GIT_WORK_TREE", self.root)
            .env("HOME", self.temp)
            .env("TMPDIR", self.temp)
            .env("TMP", self.temp)
            .env("TEMP", self.temp)
            .args(["--no-pager", "--literal-pathspecs"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000);
            if let Some(dir) = std::env::var_os("SystemRoot") {
                command.env("SystemRoot", dir);
            }
        }
        command
    }

    fn paths(&self, args: &[&str], prefix: &Path) -> io::Result<Vec<u8>> {
        let mut command = self.command();
        command.args(args).arg("--");
        if !prefix.as_os_str().is_empty() {
            command.arg(prefix);
        }
        run(&mut command, self.stop)
    }

    fn working_changes(&self, prefix: &Path) -> io::Result<(Status, Ignored)> {
        let index = self.git.join("index");
        if index.try_exists()? {
            copy_index(self.api, &index, &self.temp.join("index"))?;
        }
        let exclude = self.git.join("info/exclude");
        if exclude.try_exists()? {
            fs::create_dir(self.temp.join("info"))?;
            fs::write(
                self.temp.join("info/exclude"),
                read(self.api, &exclude, 1 << 20)?,
            )?;
        }
        let changes = self.paths(
            &[
                "status",
                "--porcelain=v1",
                "-z",
                "--no-renames",
                "--ignore-submodules=all",
                "--untracked-files=normal",
                "--ignored=matching",
            ],
            prefix,
        )?;
        let (mut states, collapsed, mut ignored) = parse(&changes, prefix)?;
        // Git 可能把整个未跟踪或忽略目录折叠成一条记录. 仅进入这类目录后才请求明细
        if collapsed {
            let expanded = self.paths(
                &[
                    "status",
                    "--porcelain=v1",
                    "-z",
                    "--no-renames",
                    "--ignore-submodules=all",
                    "--untracked-files=all",
                    "--ignored=traditional",
                ],
                prefix,
            )?;
            states = parse(&expanded, prefix)?.0;
            ignored.clear();
        }
        Ok((states, ignored))
    }
    fn committed(&self, prefix: &Path, outgoing: Option<&str>) -> io::Result<Status> {
        let mut states = Status::new();
        if let Some(upstream) = outgoing {
            // 只取分叉点到本地提交的净变化, 不把上游一侧的改动标成待推送
            let range = format!("{upstream}...HEAD");
            let paths = self.paths(
                &[
                    "diff",
                    "--name-only",
                    "-z",
                    "--no-renames",
                    "--no-ext-diff",
                    "--no-textconv",
                    "--ignore-submodules=all",
                    &range,
                ],
                prefix,
            )?;
            merge_paths(&mut states, &paths, prefix, State::Outgoing)?;
        }
        // 只读取当前层的提交树, 避免为根目录的几十行列出仓库的全部文件
        // 新目录或缺少对象时保留已知改动, 不将未确认的条目标为未修改
        {
            let mut tree = OsString::from("HEAD:");
            for (i, part) in prefix.iter().enumerate() {
                if i > 0 {
                    tree.push("/");
                }
                tree.push(part);
            }
            if let Ok(data) = run(
                self.command().args(["ls-tree", "-z"]).arg(tree).arg("--"),
                self.stop,
            ) {
                for record in data.split(|&b| b == 0).filter(|r| !r.is_empty()) {
                    if record.starts_with(b"160000 ") {
                        continue;
                    }
                    let start = record.iter().position(|&b| b == b'\t').ok_or(InvalidData)?;
                    add(
                        &mut states,
                        &record[start + 1..],
                        Path::new(""),
                        State::Clean,
                    )?;
                }
            }
        }
        if (self.stop)() {
            return Err(Interrupted.into());
        }
        Ok(states)
    }
}

pub fn status(
    api: &dyn Platform,
    path: &Path,
    stop: &(impl Fn() -> bool + Sync),
) -> io::Result<Status> {
    inspect(api, path, true, stop)?.states
}
pub fn inspect(
    api: &dyn Platform,
    path: &Path,
    files: bool,
    stop: &(impl Fn() -> bool + Sync),
) -> io::Result<Report> {
    inspect_with(api, path, files, None, None, stop)
}

fn repository_root<'a>(api: &dyn Platform, path: &'a Path) -> io::Result<&'a Path> {
    if !path.is_absolute() || api.preview_summary_access(path) != PreviewAccess::Local {
        return Err(Unsupported.into());
    }
    path.ancestors()
        .take(64)
        .find(|p| p.join(".git").exists())
        .ok_or(Unsupported.into())
}

fn inspect_with(
    api: &dyn Platform,
    path: &Path,
    files: bool,
    configured: Option<&Path>,
    previous: Option<&Report>,
    stop: &(impl Fn() -> bool + Sync),
) -> io::Result<Report> {
    let root = repository_root(api, path)?;
    if stop() {
        return Err(Interrupted.into());
    }
    let prefix = path.strip_prefix(root).map_err(|_| InvalidData)?;
    let git = root.join(".git");
    for dir in [&git, &git.join("objects"), &git.join("refs")] {
        if api.preview_summary_access(dir) != PreviewAccess::Local || !dir.is_dir() {
            return Err(Unsupported.into());
        }
    }
    if git.join("objects/info/alternates").try_exists()? || git.join("commondir").try_exists()? {
        return Err(Unsupported.into());
    }
    let exe = match configured {
        Some(p) if local_git(api, p) => p.to_owned(),
        Some(_) => return Err(Unsupported.into()),
        None => executable(api).ok_or(Unsupported)?,
    };
    let private = tempfile::Builder::new().prefix("xfm-status-").tempdir()?;
    let temp = private.path();
    fs::create_dir(temp.join("refs"))?;
    fs::create_dir(temp.join("objects"))?;
    let mut watch = Watch::default();
    for file in ["HEAD", "config", "packed-refs", "shallow"] {
        watch.add(&git.join(file));
    }
    let mut work = Watch::default();
    if files {
        work.add(&git.join("index"));
        work.add(&git.join("info/exclude"));
        for dir in path.ancestors().take_while(|dir| dir.starts_with(root)) {
            work.add(&dir.join(".gitignore"));
        }
    }
    let (mut repository, tip) = repository::head(api, &git, &mut watch)?;
    let previous = previous.filter(|r| {
        r.base.is_some()
            && r.tip == tip
            && repository.branch == r.repository.branch
            && !r.watch.changed()
    });
    let mut base = None;
    let mut config = String::from("[core]\n\tfsmonitor = false\n\tuntrackedCache = false\n");
    if cfg!(windows) {
        config.push_str("\tignorecase = true\n\tfilemode = false\n\tautocrlf = true\n");
    }
    if tip.as_ref().is_some_and(|hash| hash.len() == 64) {
        config.push_str("\trepositoryFormatVersion = 1\n[extensions]\n\tobjectFormat = sha256\n");
    }
    fs::write(
        temp.join("HEAD"),
        format!("{}\n", tip.as_deref().unwrap_or("ref: refs/heads/empty")),
    )?;
    fs::write(temp.join("config"), config)?;
    let ctx = Context {
        api,
        git: &git,
        temp,
        root,
        exe: &exe,
        stop,
    };
    // 工作区只读取隔离索引, 提交树和上游只读取本地对象和引用, 两路可以并行
    let states = if let Some(old) = previous {
        // 工作区写入不改变提交树和本地分支, 只重新查询工作区
        repository = old.repository.clone();
        watch = old.watch.clone();
        base = old.base.clone();
        ctx.working_changes(prefix)
    } else {
        std::thread::scope(|scope| {
            let work = if files && tip.is_some() {
                std::thread::Builder::new()
                    .spawn_scoped(scope, || ctx.working_changes(prefix))
                    .ok()
            } else {
                None
            };
            let outgoing = if repository.sync == SyncState::Unknown
                && let Some(ref id) = tip
            {
                repository::compare(&ctx, &mut repository, id, &mut watch).unwrap_or(None)
            } else {
                None
            };
            if !files {
                return Ok((Status::new(), Ignored::new()));
            }
            let committed = tip
                .as_ref()
                .map(|_| ctx.committed(prefix, outgoing.as_deref()));
            let states = match work {
                Some(worker) => worker.join().map_err(|_| InvalidData)??,
                None => ctx.working_changes(prefix)?,
            };
            // 差异读取失败时仅展示已核实的本地变化, 不把未知状态标成未修改
            if let Some(Ok(known)) = committed {
                base = Some(Arc::new(known));
            }
            Ok(states)
        })
    };
    let mut ignored = Ignored::new();
    let states = states.map(|(mut states, dirs)| {
        ignored = dirs;
        if let Some(known) = &base {
            for (name, value) in known.iter() {
                states
                    .entry(name.clone())
                    .and_modify(|old| *old = (*value).max(*old))
                    .or_insert(*value);
            }
        }
        states
    });
    if stop() {
        return Err(Interrupted.into());
    }
    Ok(Report {
        row_version: Arc::new(()),
        ignored,
        states,
        repository,
        watch,
        work,
        base,
        tip,
    })
}
fn run(command: &mut Command, stop: &dyn Fn() -> bool) -> io::Result<Vec<u8>> {
    if stop() {
        return Err(Interrupted.into());
    }
    const CAP: u64 = 4 << 20;
    let mut child = command.spawn()?;
    let Some(out) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(Unsupported.into());
    };
    std::thread::scope(|scope| {
        let reader = scope.spawn(move || {
            let mut bytes = Vec::new();
            out.take(CAP + 1).read_to_end(&mut bytes)?;
            Ok::<_, io::Error>(bytes)
        });
        let start = Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(exit)) if exit.success() => break,
                Ok(None) if !stop() && start.elapsed() < Duration::from_secs(5) => {
                    std::thread::sleep(Duration::from_millis(5))
                }
                Ok(Some(_)) => return Err(InvalidData.into()),
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(Interrupted.into());
                }
            }
        }
        let data = reader.join().map_err(|_| InvalidData)??;
        if data.len() as u64 > CAP {
            return Err(InvalidData.into());
        }
        Ok(data)
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ignored_only_records_complete_folders() {
        let (_, _, dirs) = parse(
            b"!! src/build/\0!! src/cache/a\0!! other/\0",
            Path::new("src"),
        )
        .unwrap();
        assert_eq!(dirs, Ignored::from([PathBuf::from("build")]));
    }
    #[test]
    fn exact_names_and_nested_changes() {
        let data=b"?? src/folder/new\0 M src/folder/edited\0AA src/folder/conflict\0A  src/a file\0 M src/other\0?? src/ new\0 D elsewhere/f\0";
        let (statuses, collapsed, _) = parse(data, Path::new("src")).unwrap();
        assert!(!collapsed);
        assert_eq!(statuses.len(), 4);
        for (name, value) in [
            ("folder", State::Conflict),
            ("a file", State::Added),
            ("other", State::Modified),
            (" new", State::Untracked),
        ] {
            assert_eq!(statuses.get(std::ffi::OsStr::new(name)), Some(&value));
        }
    }
    #[test]
    fn private_index_keeps_the_original_stat_boundary() {
        #[cfg(target_os = "macos")]
        use xfm_platform_macos::Mac as Local;
        #[cfg(windows)]
        use xfm_platform_windows::Windows as Local;
        let folder = tempfile::tempdir().unwrap();
        let source = folder.path().join("original");
        let copy = folder.path().join("copy");
        fs::write(&source, b"local index").unwrap();
        let old = std::time::UNIX_EPOCH + Duration::from_secs(1_600_000_000);
        fs::File::options()
            .write(true)
            .open(&source)
            .unwrap()
            .set_modified(old)
            .unwrap();
        copy_index(&Local, &source, &copy).unwrap();
        for path in [&source, &copy] {
            assert_eq!(fs::metadata(path).unwrap().modified().unwrap(), old);
            assert_eq!(fs::read(path).unwrap(), b"local index");
        }
        assert!(copy_index(&Local, &source, &copy).is_err());
    }

    #[test]
    fn live_isolated_index_and_ignored_paths() {
        #[cfg(target_os = "macos")]
        use xfm_platform_macos::Mac as Local;
        #[cfg(windows)]
        use xfm_platform_windows::Windows as Local;
        let Some(exe) = executable(&Local) else {
            return;
        };
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().join("test repo");
        fs::create_dir(&dir).unwrap();
        let git = |args: &[&str]| {
            let output = Command::new(&exe)
                .current_dir(&dir)
                .env("HOME", home.path())
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", home.path().join("no-config"))
                .env_remove("GIT_DIR")
                .env_remove("GIT_WORK_TREE")
                .env_remove("GIT_INDEX_FILE")
                .args(args)
                .output()
                .unwrap();
            assert!(output.status.success());
        };
        git(&["init", "--template=", "-q"]);
        fs::create_dir(dir.join("sub")).unwrap();
        fs::write(dir.join("sub/staged.txt"), "abc").unwrap();
        git(&["add", "--", "sub/staged.txt"]);
        let index = fs::read(dir.join(".git/index")).unwrap();
        fs::write(dir.join("sub/other.txt"), "abc").unwrap();
        fs::write(dir.join(".gitignore"), "*.skip\ncache/\n").unwrap();
        fs::create_dir(dir.join("cache")).unwrap();
        fs::write(dir.join("cache/log"), "ignore").unwrap();
        fs::create_dir(dir.join("fresh")).unwrap();
        fs::write(dir.join("fresh/new"), "untracked").unwrap();
        fs::write(dir.join("fresh/tmp.skip"), "ignored").unwrap();
        fs::write(dir.join("sub/cache.skip"), "abc").unwrap();
        let get = |path: &Path| status(&Local, path, &|| false).unwrap();
        assert_eq!(
            get(&dir.join("cache"))[std::ffi::OsStr::new("log")],
            State::Ignored
        );
        let fresh = get(&dir.join("fresh"));
        assert_eq!(fresh[std::ffi::OsStr::new("new")], State::Untracked);
        assert_eq!(fresh[std::ffi::OsStr::new("tmp.skip")], State::Ignored);
        let states = get(&dir.join("sub"));
        assert_eq!(states.len(), 3);
        assert_eq!(
            states.get(std::ffi::OsStr::new("cache.skip")),
            Some(&State::Ignored)
        );
        assert_eq!(
            states.get(std::ffi::OsStr::new("staged.txt")),
            Some(&State::Added)
        );
        assert_eq!(
            states.get(std::ffi::OsStr::new("other.txt")),
            Some(&State::Untracked)
        );
        assert_eq!(
            get(&dir).get(std::ffi::OsStr::new("sub")),
            Some(&State::Added)
        );
        assert_eq!(fs::read(dir.join(".git/index")).unwrap(), index);
        assert!(status(&Local, &dir, &|| true).is_err());
    }
    #[test]
    fn local_tracking_states_and_changes_are_independent() {
        use SyncState::*;
        use std::ffi::OsStr;
        #[cfg(target_os = "macos")]
        use xfm_platform_macos::Mac as Local;
        #[cfg(windows)]
        use xfm_platform_windows::Windows as Local;
        let Some(exe) = executable(&Local) else {
            return;
        };
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().join("repo");
        fs::create_dir(&dir).unwrap();
        let git = |args: &[&str]| {
            let mut cmd = Command::new(&exe);
            cmd.env_clear();
            if let Some(root) = std::env::var_os("SystemRoot") {
                cmd.env("SystemRoot", root);
            }
            let out = cmd
                .current_dir(&dir)
                .env("HOME", home.path())
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", home.path().join("no-config"))
                .env("GIT_ALLOW_PROTOCOL", "")
                .args([
                    "-c",
                    "user.name=Test",
                    "-c",
                    "user.email=test@example.invalid",
                ])
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "{args:?}");
            String::from_utf8(out.stdout).unwrap().trim().to_owned()
        };
        git(&["init", "-q", "--template=", "-b", "main"]);
        let get = |files| inspect(&Local, &dir, files, &|| false).unwrap();
        assert_eq!(get(false).repository.sync, NoCommits);
        fs::create_dir(dir.join("src")).unwrap();
        fs::write(dir.join("src/a.txt"), "old").unwrap();
        fs::write(dir.join("stable"), "stable").unwrap();
        git(&["add", "."]);
        let tree = git(&["write-tree"]);
        let first = git(&["commit-tree", &tree, "-m", "one"]);
        git(&["update-ref", "HEAD", &first]);
        assert_eq!(get(false).repository.sync, NoUpstream);
        git(&["config", "branch.main.remote", "team"]);
        git(&["config", "branch.main.merge", "refs/heads/release"]);
        git(&[
            "config",
            "remote.team.fetch",
            "+refs/heads/*:refs/remotes/team/*",
        ]);
        let remote = "refs/remotes/team/release";
        let missing = get(false);
        assert_eq!(missing.repository.sync, Unknown);
        assert_eq!(missing.repository.upstream.as_deref(), Some("team/release"));
        git(&["update-ref", remote, &first]);
        assert!(missing.watch.changed());
        git(&["pack-refs", "--all"]);
        let clean = get(true);
        assert_eq!(
            clean.repository.sync,
            Counts {
                ahead: 0,
                behind: 0
            }
        );
        assert_eq!(clean.states.unwrap()[OsStr::new("src")], State::Clean);
        // 连续刷新和切换到子目录后返回应复用原结果. 修改同长度深层文件需自动失效
        let mut cache = Cache::default();
        validate_executable(&Local, &exe).unwrap();
        #[cfg(target_os = "macos")]
        for invalid in ["git", "/usr/bin/git", "/usr/bin/true"] {
            assert!(!local_git(&Local, Path::new(invalid)));
        }
        #[cfg(windows)]
        for invalid in [
            r"git.exe",
            r"\\server\share\git.exe",
            r"D:\foo\..\git.exe",
            r"D:\foo.exe",
        ] {
            assert!(!local_git(&Local, Path::new(invalid)));
        }
        let fetch = |cache: &mut Cache, p: &Path| {
            cache.get(&Local, p, true, Some(&exe), &|| false).unwrap()
        };
        let before = fetch(&mut cache, &dir);
        assert!(cache.watching());
        let sub = dir.join("src");
        fetch(&mut cache, &sub);
        for _ in 0..3 {
            cache.retain(&[(&dir, true), (&sub, true)]);
            cache.poll(true);
            assert!(Arc::ptr_eq(&before, &fetch(&mut cache, &dir)));
        }
        fs::write(dir.join("src/a.txt"), "new").unwrap();
        let start = Instant::now();
        loop {
            cache.poll(false);
            if cache.needs_update(&dir, true) && cache.needs_update(&sub, true) {
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(4));
            std::thread::sleep(Duration::from_millis(20));
        }
        let after = fetch(&mut cache, &dir);
        assert_eq!(
            after.states.as_ref().unwrap()[OsStr::new("src")],
            State::Modified
        );
        assert!(Arc::ptr_eq(
            before.base.as_ref().unwrap(),
            after.base.as_ref().unwrap()
        ));
        assert_eq!(
            fetch(&mut cache, &sub).states.as_ref().unwrap()[OsStr::new("a.txt")],
            State::Modified
        );
        cache.retain(&[(&dir, false)]);
        assert!(!cache.watching());
        git(&["add", "src"]);
        let second = git(&[
            "commit-tree",
            &git(&["write-tree"]),
            "-p",
            &first,
            "-m",
            "two",
        ]);
        git(&["update-ref", "HEAD", &second]);
        assert!(clean.watch.changed());
        let pending = get(true);
        assert_eq!(
            pending.repository.sync,
            Counts {
                ahead: 1,
                behind: 0
            }
        );
        let states = pending.states.unwrap();
        assert_eq!(states[OsStr::new("src")], State::Outgoing);
        assert_eq!(states[OsStr::new("stable")], State::Clean);
        assert_eq!(
            status(&Local, &dir.join("src"), &|| false).unwrap()[OsStr::new("a.txt")],
            State::Outgoing
        );
        let other = git(&["commit-tree", &tree, "-p", &first, "-m", "other"]);
        git(&["update-ref", remote, &other]);
        assert_eq!(
            get(false).repository.sync,
            Counts {
                ahead: 1,
                behind: 1
            }
        );
        fs::write(dir.join("src/a.txt"), "latest change").unwrap();
        assert_eq!(
            get(true).states.unwrap()[OsStr::new("src")],
            State::Modified
        );
        git(&["update-ref", remote, &second]);
        let synced = get(true);
        assert_eq!(
            synced.repository.sync,
            Counts {
                ahead: 0,
                behind: 0
            }
        );
        assert_eq!(synced.states.unwrap()[OsStr::new("src")], State::Modified);
        let newer = git(&["commit-tree", &tree, "-p", &second, "-m", "newer"]);
        git(&["update-ref", remote, &newer]);
        assert_eq!(
            get(false).repository.sync,
            Counts {
                ahead: 0,
                behind: 1
            }
        );
        git(&["update-ref", "--no-deref", "HEAD", &second]);
        assert_eq!(get(false).repository.sync, Detached);
    }
}
