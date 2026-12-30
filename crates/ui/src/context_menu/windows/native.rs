//! 固定的是提供者, 只在本次菜单会话内绑定真实子菜单, 不保存命令 ID 或样本名
use super::*;
use xfm_platform::{ShellRow, shell_caption};

pub(super) struct Pending {
    pub(super) root: Vec<ShellRow>,
    children: Vec<u32>,
}

pub(super) fn slot(row: &Row) -> Option<u32> {
    if let Action::Branch(id) = row.action
        && is_quick(id)
        && priority::base(id) == id
        && (row.binding.is_none()
            || row
                .binding
                .as_deref()
                .is_some_and(|b| b.starts_with("branch:")))
    {
        Some(id)
    } else {
        None
    }
}

pub(super) fn archive_hint(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            xfm_core::menu_apps::ARCHIVES
                .split_ascii_whitespace()
                .any(|s| s.eq_ignore_ascii_case(ext))
        })
}

pub(super) fn prefetch_target(row: &Row) -> Option<u32> {
    if matches!(row.action, Action::Branch(0)) {
        Some(0)
    } else {
        slot(row)
    }
}

fn matching_child(name: &str, rows: &[ShellRow]) -> Option<u32> {
    let mut matches = rows
        .iter()
        .filter(|r| shell_caption(&r.label).eq_ignore_ascii_case(name));
    let r = matches.next()?;
    (matches.next().is_none() && r.enabled && r.submenu).then_some(r.id)
}

// 只查看已识别的原生级联. 发送到, 打开方式和其他未知子菜单仍等用户展开
fn provider_children(rows: &[ShellRow]) -> Vec<u32> {
    rows.iter()
        .filter(|r| r.enabled && r.submenu && r.id > 0x10000 && r.id < QUICK)
        .filter_map(|r| {
            let name = shell_caption(&r.label);
            layout::provider(&name)?;
            matching_child(&name, rows)
        })
        .collect()
}

// 低于 0x10000 的编号是可执行命令. 只排入已核实的子菜单编号, 不展开未知菜单
pub(super) fn begin_batch(rows: &[ShellRow], send: &mpsc::SyncSender<u32>) -> Vec<u32> {
    let mut children = provider_children(rows);
    let mut count = 0;
    for &child in &children {
        if send.try_send(child).is_err() {
            break;
        }
        count += 1;
    }
    children.truncate(count);
    children
}

// 只折叠同一份 Shell 结果里唯一对应的普通命令. 不按文件名模板, 品牌关键字或位置猜测
pub(super) fn remove_duplicates(rows: &mut Vec<Row>, children: &[Row]) {
    let mut remove = HashSet::new();
    for child in children
        .iter()
        .filter(|r| matches!(r.action, Action::Shell(_)) && r.enabled)
    {
        let same = |row: &Row| {
            row.label == child.label
                && row.verb == child.verb
                && row.checked == child.checked
                && row.enabled
                && matches!(row.action, Action::Shell(_))
        };
        let mut matches = rows.iter().filter(|row| same(row));
        if let Some(Row {
            action: Action::Shell(id),
            ..
        }) = matches.next()
            && matches.next().is_none()
            && children.iter().filter(|r| same(r)).count() == 1
        {
            remove.insert(*id);
        }
    }
    rows.retain(|r| !matches!(r.action,Action::Shell(id) if remove.contains(&id)));
}

// 固定决定入口放在哪里, 不决定是否去重. 直接显示时单独收纳尚未固定的扩展,
// 保留其真实命令编号, 其余 Windows 操作仍在主菜单的原位置
pub(super) fn organize(
    rows: &mut Vec<Row>,
    providers: &[u32],
    branches: &mut HashMap<u32, Vec<Row>>,
    inline: bool,
) {
    for id in providers {
        if let Some(children) = branches.get(id) {
            remove_duplicates(rows, children);
        }
    }
    if !inline {
        return;
    }
    let provider = |r: &Row| matches!(r.action, Action::Branch(id) if providers.contains(&id));
    let Some(at) = rows.iter().position(provider) else {
        return;
    };
    let mut other: Vec<_> = rows.extract_if(at.., |r| provider(r)).collect();
    access::assign(&mut other, &[]);
    branches.insert(OTHER_EXTENSIONS, other);
    let mut entry = Row::new(tr("其他 Windows 操作"), Action::Branch(OTHER_EXTENSIONS));
    entry.icon = "menu-windows";
    rows.insert(at, entry);
}

impl Popup {
    // 复用同一 STA 和同一份真实选区, 等已识别的原生级联齐全再一次性公布其余操作
    pub(super) fn receive_native(&mut self, parent: u32, rows: Vec<ShellRow>, in_flight: Vec<u32>) {
        let batch = if parent == 0 {
            let mut children = provider_children(&rows);
            for link in &self.shortcuts {
                if let Some(id) = link.child
                    && !children.contains(&id)
                {
                    children.push(id);
                }
            }
            self.requested.extend(in_flight);
            Pending {
                root: rows,
                children,
            }
        } else {
            self.receive(parent, rows, &[]);
            let Some(batch) = self.native.take() else {
                return;
            };
            *batch
        };
        for &child in &batch.children {
            if !self.branches.contains_key(&child)
                && (!self.requested.insert(child) || self.dispatch(child))
            {
                self.native = Some(Box::new(batch));
                return;
            }
        }
        if self.routes.get(&ROOT) == Some(&0) {
            self.feedback = None;
        }
        self.receive(0, batch.root, &batch.children);
    }

    pub(super) fn promote_native(&mut self, rows: &mut Vec<Row>) {
        for row in &self.root {
            let Some(id) = slot(row) else { continue };
            if self.routes.get(&id) != Some(&0) {
                // 定向级联已就绪. 留下原会话的命令, 完整菜单只负责移除重复入口和散项
                if self.branches.contains_key(&id)
                    && let Some((index, _)) = layout::match_submenu(&row.label, rows)
                {
                    rows.remove(index);
                }
                continue;
            }
            self.routes.remove(&id);
            // 普通固定分支不提前展开未知级联, 保留完整菜单返回的真实编号
            if matches!(
                priority::source(id),
                Some(xfm_platform::PinnedHandler::Registered(_))
            ) {
                if let Some((index, child)) = layout::match_submenu(&row.label, rows) {
                    self.redirects.insert(id, child);
                    rows.remove(index);
                } else {
                    self.branches
                        .insert(id, vec![Row::disabled(tr("没有可用的扩展命令"))]);
                }
                continue;
            }
            // 经典扩展没有同名级联时, 仍由原定向处理器按需提供菜单
            let Some((index, child)) = layout::match_submenu(&row.label, rows) else {
                continue;
            };
            let Some(children) = self.branches.get(&child) else {
                continue;
            };
            if !children.iter().any(|r| r.enabled) {
                continue;
            }
            self.redirects.insert(id, child);
            rows.remove(index);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unpinned_cascade_keeps_only_live_children_in_both_layouts() {
        for inline in [true, false] {
            let mut root = vec![
                Row::new("Bandizip", Action::Branch(91)),
                Row::new("Extract all", Action::Shell(1)),
                Row::new("Extract here", Action::Shell(2)),
                Row::new("Send to", Action::Branch(92)),
            ];
            let mut branches =
                HashMap::from([(91, vec![Row::new("Extract here", Action::Shell(3))])]);
            organize(&mut root, &[91], &mut branches, inline);
            assert_eq!(root.len(), 3);
            assert!(matches!(root[1].action, Action::Shell(1)));
            assert!(matches!(root[2].action, Action::Branch(92)));
            let providers = if inline {
                assert!(matches!(root[0].action, Action::Branch(OTHER_EXTENSIONS)));
                &branches[&OTHER_EXTENSIONS]
            } else {
                assert!(!branches.contains_key(&OTHER_EXTENSIONS));
                &root
            };
            assert!(matches!(providers[0].action, Action::Branch(91)));
            assert!(matches!(branches[&91][0].action, Action::Shell(3)));
        }
    }

    #[test]
    fn promoted_cascade_removes_mirrors_without_an_empty_wrapper() {
        let mut root = vec![Row::new("Extract here", Action::Shell(2))];
        let mut branches = HashMap::from([(91, vec![Row::new("Extract here", Action::Shell(3))])]);
        organize(&mut root, &[91], &mut branches, true);
        assert!(root.is_empty());
        assert!(!branches.contains_key(&OTHER_EXTENSIONS));
    }

    #[test]
    fn unpinned_providers_share_one_entry_and_keep_unconfirmed_commands() {
        let mut root = vec![
            Row::new("7-Zip", Action::Branch(92)),
            Row::new("Extract here", Action::Shell(1)),
            Row::new("Bandizip", Action::Branch(91)),
        ];
        let mut branches = HashMap::new();
        organize(&mut root, &[91, 92], &mut branches, true);
        assert_eq!(root.len(), 2);
        assert!(matches!(root[1].action, Action::Shell(1)));
        let providers = &branches[&OTHER_EXTENSIONS];
        assert_eq!(providers.len(), 2);
        assert!(matches!(providers[0].action, Action::Branch(92)));
        assert!(matches!(providers[1].action, Action::Branch(91)));
    }

    #[test]
    fn exact_live_duplicates_only() {
        let mut extract = Row::new("Extract", Action::Shell(1));
        extract.verb = "extract".into();
        let mut rows = vec![
            extract,
            Row::new("Extract", Action::Shell(2)),
            Row::new("Compress A.7z", Action::Shell(3)),
            Row::new("Compress B.7z", Action::Shell(4)),
            Row::new("Open", Action::Shell(5)),
            Row::new("Open", Action::Shell(6)),
        ];
        let children = vec![
            Row::new("Extract", Action::Shell(7)),
            Row::new("Compress A.7z", Action::Shell(8)),
            Row::new("Open", Action::Shell(9)),
        ];
        remove_duplicates(&mut rows, &children);
        assert_eq!(
            rows.iter().map(|r| r.label.as_str()).collect::<Vec<_>>(),
            ["Extract", "Compress B.7z", "Open", "Open"]
        );
        assert_eq!(rows[0].verb, "extract");
    }
    #[test]
    fn require_unique_enabled_child_for_selected_provider() {
        let row = || ShellRow {
            origin: None,
            label: "Bandizip (&B)".into(),
            verb: String::new(),
            id: 65544,
            enabled: true,
            submenu: true,
            checked: false,
        };
        assert_eq!(matching_child("Bandizip", &[row()]), Some(65544));
        assert_eq!(matching_child("Bandizip", &[row(), row()]), None);
        assert_eq!(
            matching_child(
                "Bandizip",
                &[ShellRow {
                    submenu: false,
                    ..row()
                }]
            ),
            None
        );
        assert_eq!(matching_child("WinRAR", &[row()]), None);
        assert_eq!(provider_children(&[row()]), [65544]);
        let (send, receive) = mpsc::sync_channel(1);
        for id in [0, 1, 0xffff, 0x10000, QUICK] {
            assert!(begin_batch(&[ShellRow { id, ..row() }], &send).is_empty());
        }
        assert!(begin_batch(&[row(), row()], &send).is_empty());
        assert!(receive.try_recv().is_err());
        assert_eq!(begin_batch(&[row()], &send), [65544]);
        assert!(begin_batch(&[row()], &send).is_empty());
        assert_eq!(receive.try_recv(), Ok(65544));
        let pair = [
            row(),
            ShellRow {
                origin: None,
                id: 65545,
                label: "7-Zip".into(),
                ..row()
            },
        ];
        assert_eq!(begin_batch(&pair, &send), [65544]);
        assert_eq!(receive.try_recv(), Ok(65544));
        let (queue, events) = mpsc::sync_channel(3);
        assert_eq!(begin_batch(&pair, &queue), [65544, 65545]);
        assert_eq!(events.try_iter().collect::<Vec<_>>(), [65544, 65545]);
        drop(receive);
        assert!(begin_batch(&[row()], &send).is_empty());
        assert!(provider_children(&[row(), row()]).is_empty());
        for name in ["Send to", "Open with", "My Bandizip", "Bandizip tools"] {
            assert!(
                provider_children(&[ShellRow {
                    origin: None,
                    label: name.into(),
                    ..row()
                }])
                .is_empty()
            );
        }
        assert!(
            provider_children(&[ShellRow {
                enabled: false,
                ..row()
            }])
            .is_empty()
        );
    }
}
