use std::time::{Duration, Instant};

const SETTLE: Duration = Duration::from_millis(500);
const QUIET: Duration = Duration::from_secs(3);
const RESET: Duration = Duration::from_secs(15);
const BACKOFF: [u64; 4] = [10, 30, 60, 300];

/// 每行独立合并写入. 只记最近三个不同的秒, 成批复制不会占用大量内存.
pub(super) struct Activity {
    origin: Instant,
    seconds: [u64; 3],
    last: Instant,
    next: Option<Instant>,
    level: usize,
    pending: bool,
    granted: bool,
}

impl Activity {
    pub fn new(now: Instant) -> Self {
        Self {
            origin: now,
            seconds: [u64::MAX; 3],
            last: now,
            next: None,
            level: 0,
            pending: false,
            granted: false,
        }
    }

    pub fn change(&mut self, now: Instant) {
        if now.duration_since(self.last) >= RESET {
            *self = Self::new(now);
        }
        self.pending = true;
        self.last = now;
        let sec = now.duration_since(self.origin).as_secs();
        if self.seconds[2] != sec {
            self.seconds.rotate_left(1);
            self.seconds[2] = sec;
        }
        if self.next.is_none() && self.seconds[0] <= sec && sec - self.seconds[0] < 5 {
            self.next = Some(now + Duration::from_secs(BACKOFF[0]));
        }
    }

    pub fn waiting(&self) -> bool {
        self.pending && !self.granted
    }

    pub fn started(&mut self) {
        self.granted = false;
    }

    pub fn deadline(&self) -> Instant {
        if !self.pending {
            self.last + RESET
        } else if let Some(limit) = self.next {
            limit.min(self.last + QUIET)
        } else {
            self.last + SETTLE
        }
    }

    /// 超时只开放一次重算. 没有新的变化就只清退记录, 不再发起扫描.
    pub fn tick(&mut self, now: Instant) -> bool {
        if !self.pending || now < self.deadline() {
            return false;
        }
        self.pending = false;
        // 到期与后台任务实际开始之间仍可能有新通知, 不能让它们一直推迟本轮.
        self.granted = true;
        if self.next.is_some() {
            self.level = (self.level + 1).min(BACKOFF.len() - 1);
            self.next = Some(now + Duration::from_secs(BACKOFF[self.level]));
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bursts_count_once_and_idle_never_rescans() {
        let t = Instant::now();
        let mut a = Activity::new(t);
        for i in 0..100 {
            a.change(t + Duration::from_millis(i));
        }
        assert!(!a.tick(t + Duration::from_millis(598)));
        assert!(a.tick(t + Duration::from_millis(599)));
        assert!(!a.tick(t + RESET));
    }

    #[test]
    fn notifications_between_deadline_and_execution_do_not_starve_work() {
        let t = Instant::now();
        let mut a = Activity::new(t);
        for n in 0..=12 {
            a.change(t + Duration::from_secs(n));
        }
        assert!(a.tick(t + Duration::from_secs(12)));
        a.change(t + Duration::from_millis(12050));
        assert!(!a.waiting());
        a.started();
        assert!(a.waiting());
    }

    #[test]
    fn busy_period_has_a_hard_deadline_and_quiet_finishes_early() {
        let start = Instant::now();
        let at = |n| start + Duration::from_secs(n);
        let mut a = Activity::new(start);
        let mut runs = Vec::new();
        for n in 0..=704 {
            a.change(at(n));
            if a.tick(at(n)) {
                runs.push(n);
            }
        }
        assert_eq!(runs, [12, 42, 102, 402, 702]);
        assert!(!a.tick(at(706)));
        assert!(a.tick(at(707)));
        assert_eq!(a.deadline(), at(719));
        a.change(at(720));
        assert_eq!(a.deadline(), at(720) + SETTLE);
    }
}
