//! 限制同时执行的复制调用.写完立即让出名额, 各线程仍用原句柄完成刷盘和源复核.
use std::{
    sync::{Condvar, Mutex},
    time::Duration,
};

pub(super) struct Writers {
    state: Mutex<State>,
    ready: Condvar,
}
struct State {
    active: usize,
    limit: usize,
    lanes: usize,
    samples: usize,
    writing: Duration,
    total: Duration,
}
struct Permit<'a>(&'a Writers);
impl Drop for Permit<'_> {
    fn drop(&mut self) {
        let mut state = self
            .0
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.active -= 1;
        self.0.ready.notify_one();
    }
}

impl Writers {
    pub(super) fn new(lanes: usize) -> Self {
        Self {
            state: Mutex::new(State {
                active: 0,
                limit: lanes.min(8),
                lanes,
                samples: 0,
                writing: Duration::ZERO,
                total: Duration::ZERO,
            }),
            ready: Condvar::new(),
        }
    }
    pub(super) fn write<T>(&self, f: impl FnOnce() -> T) -> T {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while state.active >= state.limit {
            state = self
                .ready
                .wait(state)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        state.active += 1;
        drop(state);
        let _permit = Permit(self);
        f()
    }
    pub(super) fn observe(&self, write: Duration, total: Duration) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.writing += write;
        state.total += total;
        state.samples += 1;
        if state.samples == 128 {
            // 用最近一组复制在整个 I/O 周期的占比估计所需名额.每次最多增减两个.
            let demand = (state.writing.as_nanos() * state.lanes as u128)
                .div_ceil(state.total.as_nanos().max(1)) as usize;
            let next = (demand + 1).clamp(4, 12).min(state.lanes);
            state.limit = next.clamp(state.limit.saturating_sub(2), state.limit + 2);
            state.samples = 0;
            state.writing = Duration::ZERO;
            state.total = Duration::ZERO;
            self.ready.notify_all();
        }
    }
}
