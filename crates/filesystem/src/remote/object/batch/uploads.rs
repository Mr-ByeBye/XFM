use super::*;

impl Plan {
    /// 仅从上传失败清单移除绑定到已处理分片会话的行. 可能涉及磁盘读写, 在后台调用.
    pub fn resolve_upload(&mut self, token: [u8; 32]) -> io::Result<()> {
        if self.kind != Kind::Upload || !self.sheet.linked_uploads {
            return Ok(());
        }
        let count = self.count();
        let errors = self.sheet.errors.clone();
        let mut reader = self.sheet.reader()?;
        let check = || {
            if self.connection.connected() {
                Ok(())
            } else {
                Err(io::Error::from(io::ErrorKind::Interrupted))
            }
        };
        let matches = |step: &Step| matches!(step, Step::Put(.., Some(id)) if *id == token);
        // 未命中不创建临时副本. 命中后流式重建, 任何读写失败都保留原清单.
        let mut matched = false;
        for _ in 0..count {
            check()?;
            if matches(&read(&mut reader)?) {
                matched = true;
                break;
            }
        }
        if !matched {
            return Ok(());
        }
        reader.rewind()?;
        let mut remaining = Sheet::new()?;
        for _ in 0..count {
            check()?;
            let (row, reason) = read_record(&mut reader)?;
            let kind = *errors
                .get(reason.ok_or_else(invalid)?)
                .ok_or_else(invalid)?;
            if !matches(&row) {
                remaining.push(&row, Some(kind))?;
            }
        }
        remaining.file.flush()?;
        check()?;
        self.sheet = remaining;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failures() -> Plan {
        let connection = Connection::new(
            BucketProfile {
                endpoint: "http://127.0.0.1:1".into(),
                bucket: "xfm-fixture".into(),
                region: "auto".into(),
                ..Default::default()
            },
            "test".into(),
            "test".into(),
            String::new(),
        )
        .unwrap();
        let mut plan = Plan::probe(connection, 0).unwrap();
        plan.kind = Kind::Upload;
        plan
    }

    fn row(src: &str, token: Option<[u8; 32]>) -> Step {
        Step::Put(src.into(), "same".into(), 12, SystemTime::UNIX_EPOCH, token)
    }

    #[test]
    fn only_multipart_children_remember_the_latest_session() {
        let m = Meter::default();
        let first = m.child();
        let second = m.child();
        m.signal.remember_upload([1; 32]);
        first.remember_upload([2; 32]);
        first.remember_upload([3; 32]);
        assert_eq!(first.remembered_upload(), Some([3; 32]));
        assert!(second.remembered_upload().is_none());
        assert!(m.signal.remembered_upload().is_none());
        let raw = serde_json::to_value(row("regular", None)).unwrap();
        assert_eq!(raw["Put"].as_array().unwrap().len(), 4);
        let _: Step = serde_json::from_value(raw).unwrap();
    }

    #[test]
    fn resolving_exact_session_preserves_namesakes_order_and_failure_reasons() {
        let mut plan = failures();
        for (name, token, kind) in [
            ("first", Some([1; 32]), io::ErrorKind::TimedOut),
            ("ordinary", None, io::ErrorKind::PermissionDenied),
            ("another", Some([2; 32]), io::ErrorKind::Interrupted),
        ] {
            plan.sheet.push(&row(name, token), Some(kind)).unwrap();
        }
        plan.resolve_upload([7; 32]).unwrap();
        assert_eq!(plan.count(), 3);
        plan.resolve_upload([1; 32]).unwrap();
        assert_eq!((plan.count(), plan.size()), (2, 24));
        assert_eq!(plan.first_error(), Some(io::ErrorKind::PermissionDenied));
        assert!(plan.sample()[0].starts_with("ordinary -> same"));
        assert!(plan.sample()[1].starts_with("another -> same"));
        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("report.txt");
        plan.write_list(&dest).unwrap();
        assert_eq!(
            fs::read_to_string(dest).unwrap(),
            format!(
                "ordinary -> same\t{}\nanother -> same\t{}\n",
                io::ErrorKind::PermissionDenied,
                io::ErrorKind::Interrupted
            )
        );
        plan.resolve_upload([2; 32]).unwrap();
        assert_eq!((plan.count(), plan.size()), (1, 12));
        assert!(!plan.sheet.linked_uploads);
    }

    #[test]
    fn resolving_last_failure_can_leave_an_empty_plan() {
        let mut plan = failures();
        plan.sheet
            .push(&row("last", Some([1; 32])), Some(io::ErrorKind::TimedOut))
            .unwrap();
        let live = plan.connection.clone();
        plan.connection = live.clone().attach(Default::default());
        assert_eq!(
            plan.resolve_upload([1; 32]).unwrap_err().kind(),
            io::ErrorKind::Interrupted
        );
        assert_eq!(plan.count(), 1);
        plan.connection = live;
        plan.resolve_upload([1; 32]).unwrap();
        assert_eq!((plan.count(), plan.size()), (0, 0));
        assert!(plan.first_error().is_none());
        assert!(plan.sample().is_empty());
    }
}
