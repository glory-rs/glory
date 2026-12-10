use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, mpsc};
use std::task::{Context, Poll, Wake, Waker};
use std::time::{Duration, Instant};

pub(crate) fn wait_for_reply<F: Future + ?Sized>(mut future: Pin<&mut F>) -> F::Output {
    struct Signal(mpsc::SyncSender<()>);
    impl Wake for Signal {
        fn wake(self: Arc<Self>) {
            self.wake_by_ref();
        }

        fn wake_by_ref(self: &Arc<Self>) {
            let _ = self.0.try_send(());
        }
    }

    let (send, receive) = mpsc::sync_channel(1);
    let waker = Waker::from(Arc::new(Signal(send)));
    let mut cx = Context::from_waker(&waker);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Poll::Ready(reply) = future.as_mut().poll(&mut cx) {
            return reply;
        }
        receive
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .expect("native reply did not wake before the test deadline");
        assert!(Instant::now() < deadline, "native reply did not complete");
    }
}
