use std::pin::Pin;

use http::{Request, Response};

/// The cause of a request that failed. The client returns it as the source of [`Error::Network`].
///
/// [`Error::Network`]: crate::Error::Network
pub type TransportError = Box<dyn std::error::Error + Send + Sync>;

/// The future that a [`Transport`] returns.
pub type TransportFuture<'a> =
    Pin<Box<dyn Future<Output = Result<Response<Vec<u8>>, TransportError>> + Send + 'a>>;

/// Sends the requests of a client. The default is [`HttpTransport`].
///
/// Write your own transport to log the requests, to use another HTTP client or to test your application
/// without a network. The transport must return the body without a change, because the signature covers its
/// bytes. It must not follow a redirect, because a redirect would send the keys to another address.
///
/// [`HttpTransport`]: crate::HttpTransport
pub trait Transport: Send + Sync {
    /// Sends one request. The client drops the future when the request takes too long.
    fn send(&self, request: Request<Vec<u8>>) -> TransportFuture<'_>;
}
