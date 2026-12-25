use super::*;
use reqwest::{Method, header};

// 同一前缀的键连续出现. 只复用此次创建并仍持有句柄的父链, 预检后出现的同名目录仍拒绝合并.
pub(super) type Created = std::cell::RefCell<Vec<(String, Arc<File>)>>;
pub(super) fn ensure_directory(
    base: &Path,
    rel: &str,
    created: Option<&Created>,
) -> io::Result<(PathBuf, Vec<Arc<File>>)> {
    let mut dir = base.to_owned();
    let mut guards = vec![Arc::new(directory_guard(base)?)];
    let mut chain = created
        .map(|c| c.try_borrow_mut().map_err(|_| invalid()))
        .transpose()?;
    if dir.canonicalize()? != base {
        return Err(input());
    }
    for (i, part) in rel.split('/').filter(|s| !s.is_empty()).enumerate() {
        crate::validate_component(part.as_ref())?;
        dir.push(part);
        if let Some(chain) = chain.as_mut() {
            if let Some((name, guard)) = chain.get(i)
                && name == part
            {
                guards.push(guard.clone());
                continue;
            }
            chain.truncate(i);
        }
        match fs::create_dir(&dir) {
            Err(e) if created.is_some() || e.kind() != io::ErrorKind::AlreadyExists => {
                return Err(e);
            }
            _ => {}
        }
        let guard = Arc::new(directory_guard(&dir)?);
        let meta = dir.symlink_metadata()?;
        if !meta.is_dir()
            || meta.is_symlink()
            || crate::blocked(&meta)
            || !dir.canonicalize()?.starts_with(base)
        {
            return Err(input());
        }
        if let Some(chain) = chain.as_mut() {
            chain.push((part.to_owned(), guard.clone()));
        }
        guards.push(guard);
    }
    Ok((dir, guards))
}

#[cfg(windows)]
#[test]
fn created_chain_only_reuses_its_own_guarded_directories() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let chain = Created::default();
    ensure_directory(&base, "ours/a", Some(&chain)).unwrap();
    ensure_directory(&base, "ours/a/b", Some(&chain)).unwrap();
    fs::create_dir(base.join("ours/new")).unwrap();
    assert_eq!(
        ensure_directory(&base, "ours/new/sub", Some(&chain))
            .unwrap_err()
            .kind(),
        io::ErrorKind::AlreadyExists
    );
    assert!(!base.join("ours/new/sub").exists());
    ensure_directory(&base, "ours/other", Some(&chain)).unwrap();
}

async fn transfer(
    client: &Client<'_>,
    c: &Connection,
    prefix: &str,
    base: Option<&Path>,
    row: &Step,
    p: &Progress,
    created: Option<&Created>,
) -> io::Result<Option<Object>> {
    p.check()?;
    match row {
        Step::SaveAs(o, name) => {
            if o.key.strip_prefix(prefix) != Some(o.name.as_str())
                || !download::valid_source(name)
                || download::requires_mapping(name)
            {
                return Err(input());
            }
            let (dir, _guards) = ensure_directory(base.ok_or_else(input)?, "", None)?;
            c.fetch_as(client, o, &dir, p, None, name).await?;
        }
        Step::Fetch(o, mapped) => {
            let raw = o.key.strip_prefix(prefix).ok_or_else(input)?;
            if download::relative(raw)? != *mapped {
                return Err(input());
            }
            let rel = mapped.as_deref().unwrap_or(raw);
            let parent = rel.rsplit_once('/').map_or("", |v| v.0);
            let (dir, _guards) = ensure_directory(base.ok_or_else(input)?, parent, created)?;
            if !rel.ends_with('/') {
                c.fetch(client, o, &dir, p, None).await?;
            }
        }
        Step::Put(path, key, n, modified, _) => {
            let mut guards = Vec::new();
            for ancestor in path.ancestors().skip(1) {
                if ancestor.parent().is_none() {
                    break;
                }
                guards.push(crate::remote::object::upload_parent_guard(ancestor)?);
            }
            client.upload(path, key, p, Some((*n, *modified))).await?;
        }
        Step::Folder(key) => {
            client.preflight_create(key, p).await?;
            let response = client
                .write_request(
                    Method::PUT,
                    key,
                    &[
                        ("if-none-match", "*"),
                        ("content-type", "application/x-directory"),
                    ],
                    None,
                    p,
                )
                .await?;
            response
                .headers()
                .get(header::ETAG)
                .and_then(|v| v.to_str().ok())
                .filter(|s| listing::valid_etag(s))
                .ok_or_else(invalid)?;
        }
        Step::Copy(o, key) => {
            client.preflight_create(key, p).await?;
            let original = client.protection(o, p).await?;
            let tag = client.copy(o, key, p).await?;
            let copy = Object {
                key: key.clone(),
                name: key
                    .trim_end_matches('/')
                    .rsplit('/')
                    .next()
                    .ok_or_else(input)?
                    .into(),
                etag: Some(tag),
                ..o.clone()
            };
            original.matches(&client.protection(&copy, p).await?)?;
            p.advance(o.size);
            return Ok(Some(copy));
        }
        Step::Mode(_) | Step::Remove(_) | Step::Cleanup(..) => return Err(invalid()),
    }
    Ok(None)
}

fn source(row: &Step) -> io::Result<&Object> {
    if let Step::Remove(o) | Step::Cleanup(o, _) = row {
        Ok(o)
    } else {
        Err(invalid())
    }
}

async fn remove(
    client: &Client<'_>,
    rows: &[Step],
    m: &Meter,
    single: &mut bool,
) -> io::Result<Vec<io::Result<()>>> {
    let p = &m.signal;
    if rows.len() == 1 {
        if let Step::Cleanup(from, to) = &rows[0] {
            return Ok(vec![client.cleanup_copy(from, to, p).await]);
        }
        return Ok(vec![client.remove(source(&rows[0])?, p).await]);
    }
    // 对连续的大批量选择使用一次新的列表复核. 跳过未选项, 未被窗口覆盖的键仍逐一 HEAD.
    // 只使用原清单内的键, 即使扫描后同一前缀出现新文件也不会被纳入删除.
    let mut checked = std::collections::HashMap::new();
    if rows.len() >= 16 && !*single && matches!(&rows[0], Step::Remove(_)) {
        let mut expected = std::collections::BTreeMap::new();
        for row in rows {
            let obj = source(row)?;
            expected.insert(obj.key.as_str(), obj);
        }
        if let Some((&first, _)) = expected.first_key_value() {
            let prefix = &first[..first.rfind('/').map_or(0, |i| i + 1)];
            if let Ok(xml) = client.after(prefix, first, p).await {
                let parsed = super::scan::flat(&xml, prefix, |key, tag, n| {
                    if let Some((&k, item)) = expected.get_key_value(key) {
                        let equal = item.size == n && item.etag.as_deref() == Some(tag);
                        if checked.insert(k, equal).is_some() {
                            return Err(invalid());
                        }
                    }
                    Ok(())
                });
                if parsed.is_err() {
                    checked.clear()
                }
            }
        }
    }
    let checked = &checked;
    let mut results = stream::iter(rows)
        .map(|row| async move {
            if let Step::Cleanup(from, target) = row {
                return client.verify_copy(from, target, p).await;
            }
            let obj = source(row)?;
            match checked.get(obj.key.as_str()) {
                Some(true) => Ok(()),
                Some(false) => Err(invalid()),
                None => client.verify(obj, p).await,
            }
        })
        .buffered(WIDTH)
        .collect::<Vec<_>>()
        .await;
    let mut valid = Vec::new();
    let mut positions = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        if results[i].is_ok() {
            valid.push(source(row)?);
            positions.push(i)
        }
    }
    if valid.is_empty() {
        return Ok(results);
    }
    if valid.len() > 1 && !*single {
        match client.delete_many(&valid, p).await {
            Ok(response) => {
                for (i, r) in positions.into_iter().zip(response) {
                    results[i] = r;
                }
                return Ok(results);
            }
            Err(e) if e.kind() == io::ErrorKind::Unsupported => *single = true,
            Err(e) => return Err(e),
        }
    }
    let singles = stream::iter(valid.into_iter().zip(positions.iter().copied()))
        .map(|(o, i)| async move {
            if let Step::Cleanup(_, to) = &rows[i] {
                client.cleanup_copy(o, to, p).await
            } else {
                client.remove(o, p).await
            }
        })
        .buffered(WIDTH)
        .collect::<Vec<_>>()
        .await;
    for (i, r) in positions.into_iter().zip(singles) {
        results[i] = r
    }
    Ok(results)
}

impl Plan {
    pub(super) async fn apply(
        &mut self,
        client: &Client<'_>,
        m: &Meter,
    ) -> io::Result<Option<Self>> {
        let mut single = false;
        loop {
            let deleting = matches!(self.kind, Kind::Delete | Kind::Cleanup);
            let count = self.count();
            let c = &self.connection;
            let prefix = self.prefix.as_str();
            let dir = self.directory.as_deref();
            let mut failures = Sheet::new()?;
            failures.origin_supported = self.sheet.origin_supported;
            failures.exclusive_dirs = self.sheet.exclusive_dirs;
            let created = self.sheet.exclusive_dirs.then(Created::default);
            let created = created.as_ref();
            let mut reader = self.sheet.reader()?;
            let mut cleanup = match self.verified.take() {
                Some(s) => s,
                None => Sheet::new()?,
            };
            let previous = cleanup.count;
            let mut total = 0;
            let mut abort = false;
            while total < count {
                m.signal.check()?;
                let n = (count - total).min(if deleting { BLOCK as u64 } else { WIDTH as u64 });
                let mut rows = (0..n)
                    .map(|_| read(&mut reader))
                    .collect::<io::Result<Vec<_>>>()?;
                total += n;
                let outcome = if deleting {
                    remove(client, &rows, m, &mut single)
                        .await?
                        .into_iter()
                        .map(|r| r.map(|_| None))
                        .collect()
                } else {
                    stream::iter(rows.iter_mut())
                        .map(|row| async move {
                            let progress = m.child();
                            let result =
                                transfer(client, c, prefix, dir, row, &progress, created).await;
                            if result.is_err()
                                && let Step::Put(.., slot) = row
                                && let Some(token) = progress.remembered_upload()
                            {
                                *slot = Some(token);
                            }
                            result
                        })
                        .buffered(WIDTH)
                        .collect::<Vec<_>>()
                        .await
                };
                for (row, r) in rows.into_iter().zip(outcome) {
                    match r {
                        Ok(target) => {
                            if self.kind == Kind::Rename
                                && let (Step::Copy(o, _), Some(to)) = (&row, target)
                            {
                                cleanup.push(&Step::Cleanup(o.clone(), to), None)?;
                            }
                            if self.kind == Kind::Delete {
                                m.counters
                                    .transferred
                                    .fetch_add(row.size(), Ordering::Relaxed);
                            }
                        }
                        Err(e) => {
                            if matches!(
                                e.kind(),
                                io::ErrorKind::ResourceBusy
                                    | io::ErrorKind::TimedOut
                                    | io::ErrorKind::ConnectionAborted
                                    | io::ErrorKind::StorageFull
                            ) {
                                abort = true
                            }
                            failures.push(&row, Some(e.kind()))?;
                        }
                    }
                    m.counters.done.fetch_add(1, Ordering::Relaxed);
                }
                if abort {
                    for _ in total..count {
                        m.signal.check()?;
                        failures.push(&read(&mut reader)?, Some(io::ErrorKind::Interrupted))?;
                    }
                    break;
                }
            }
            m.signal.check()?;
            if failures.count != 0 {
                failures.file.flush()?;
                cleanup.file.flush()?;
                return Ok(Some(Self {
                    sheet: failures,
                    verified: (self.kind == Kind::Rename).then_some(cleanup),
                    kind: self.kind,
                    connection: c.clone(),
                    prefix: prefix.into(),
                    directory: self.directory.clone(),
                }));
            }
            if self.kind != Kind::Rename {
                return Ok(None);
            }
            // 整个批次完成复制和验证后才切换到删除阶段. 不能把部分复制失败的目录递归删除.
            if cleanup.count != count + previous {
                return Err(invalid());
            }
            m.counters.found.store(cleanup.count, Ordering::Relaxed);
            self.sheet = cleanup;
            self.kind = Kind::Cleanup;
            m.counters.done.store(0, Ordering::Relaxed);
            m.counters.removing.store(true, Ordering::Relaxed);
        }
    }
}
