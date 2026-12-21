use async_channel::Receiver;
use futures_lite::future;
use std::time::Duration;
use xfm_preview::Output;

pub(super) const FIRST_CONTENT_LIMIT: Duration = Duration::from_secs(12);
const TIMEOUT: &str = "预览超时, 请检查文件或网络连接后重试";
const INTERRUPTED: &str = "预览任务已中断, 请重新预览";

/// 每个请求独立持有接收端和一个首帧期限. 切换或关闭窗口时随任务一起丢弃
pub(super) struct Responses<I, T> {
    rx: Option<Receiver<Output<I>>>,
    deadline: Option<T>,
}

impl<I, T: Future<Output = ()> + Unpin> Responses<I, T> {
    pub fn new(rx: Receiver<Output<I>>, deadline: T) -> Self {
        Self {
            rx: Some(rx),
            deadline: Some(deadline),
        }
    }

    pub fn displayed(&mut self) {
        self.deadline = None;
    }

    pub async fn next(&mut self) -> Option<Output<I>> {
        let rx = self.rx.as_ref()?;
        let Some(deadline) = &mut self.deadline else {
            return rx.recv().await.ok();
        };
        // 同时就绪时优先处理内容. 中断或超时后立即释放接收端, 迟到结果不能覆盖提示
        let result = future::or(async { rx.recv().await.map_err(|_| INTERRUPTED) }, async {
            deadline.await;
            Err(TIMEOUT)
        })
        .await;
        match result {
            Ok(output) => Some(output),
            Err(reason) => {
                self.rx = None;
                Some(Output::Info(None, reason))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::{pending, ready};

    #[test]
    fn closed_before_content_shows_one_failure() {
        let (tx, rx) = async_channel::bounded::<Output<()>>(1);
        let mut replies = Responses::new(rx, pending());
        drop(tx);
        future::block_on(async {
            assert!(matches!(
                replies.next().await,
                Some(Output::Info(None, INTERRUPTED))
            ));
            assert!(replies.next().await.is_none());
        });
    }

    #[test]
    fn pdf_header_does_not_extend_deadline_or_accept_late_pages() {
        let (tx, rx) = async_channel::bounded::<Output<()>>(1);
        let mut replies = Responses::new(rx, ready(()));
        tx.try_send(Output::Pdf(2, async_channel::bounded(1).0))
            .unwrap();
        future::block_on(async {
            assert!(matches!(replies.next().await, Some(Output::Pdf(2, _))));
            assert!(matches!(
                replies.next().await,
                Some(Output::Info(None, TIMEOUT))
            ));
            let stale = xfm_preview::PdfPage {
                index: 0,
                edge: 512,
                turns: 0,
            };
            assert!(
                tx.try_send(Output::Page(stale, Some(((), (2, 2)))))
                    .is_err()
            );
            assert!(replies.next().await.is_none());
        });
    }

    #[test]
    fn displayed_content_can_wait_indefinitely_but_drop_cancels_it() {
        let (tx, rx) = async_channel::bounded::<Output<()>>(1);
        let mut replies = Responses::new(rx, ready(()));
        tx.try_send(Output::Frame {
            image: (),
            source: (1, 1),
            delay: Duration::from_secs(60),
        })
        .unwrap();
        future::block_on(async {
            assert!(matches!(replies.next().await, Some(Output::Frame { .. })));
            replies.displayed();
            assert!(future::poll_once(replies.next()).await.is_none());
        });
        drop(replies);
        assert!(tx.is_closed());
    }
}
