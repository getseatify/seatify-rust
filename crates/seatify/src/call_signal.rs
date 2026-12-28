use std::{future::poll_fn, pin::pin, task::Poll};

use tokio::sync::watch;

use crate::Error;

/// Ends the requests of a call when its [`CallGuard`] is dropped. The work of the call then still finishes, so the
/// state and the stored license stay correct.
#[derive(Clone)]
pub(crate) struct CallSignal {
    ended: watch::Receiver<()>,
    is_background: bool,
}

pub(crate) struct CallGuard {
    _sender: watch::Sender<()>,
}

impl CallSignal {
    pub(crate) fn for_call() -> (CallGuard, Self) {
        Self::new(false)
    }

    pub(crate) fn for_background() -> (CallGuard, Self) {
        Self::new(true)
    }

    fn new(is_background: bool) -> (CallGuard, Self) {
        let (sender, ended) = watch::channel(());

        (
            CallGuard { _sender: sender },
            Self {
                ended,
                is_background,
            },
        )
    }

    pub(crate) async fn send<T>(
        &self,
        request: impl Future<Output = Result<T, Error>>,
    ) -> Result<T, Error> {
        let mut ended = self.ended.clone();
        let mut ended = pin!(ended.changed());
        let mut request = pin!(request);

        poll_fn(|context| {
            if ended.as_mut().poll(context).is_ready() {
                return Poll::Ready(Err(Error::network("the call was canceled")));
            }
            request.as_mut().poll(context)
        })
        .await
    }

    /// The manager itself ended its work in the background. A request that failed then says nothing about the
    /// license or the network.
    pub(crate) fn was_stopped(&self) -> bool {
        self.is_background && self.has_ended()
    }

    /// The application dropped the call, or the manager ended its work in the background.
    pub(crate) fn has_ended(&self) -> bool {
        self.ended.has_changed().is_err()
    }
}
