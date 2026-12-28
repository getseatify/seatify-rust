use std::sync::Arc;

use http::{Request, Response};
use reqwest::redirect;
use rustls::ClientConfig;
use rustls_platform_verifier::Verifier;
use tokio::sync::OnceCell;

use crate::{Transport, TransportError, TransportFuture};

/// Sends the requests over HTTPS. It uses the proxy settings and the certificates of the system.
#[derive(Debug, Default)]
pub struct HttpTransport {
    // A system without certificates must not prevent the creation of a client, because a license file is
    // also valid without a network.
    client: OnceCell<reqwest::Client>,
}

impl HttpTransport {
    /// Creates the transport.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

impl Transport for HttpTransport {
    fn send(&self, request: Request<Vec<u8>>) -> TransportFuture<'_> {
        Box::pin(async move {
            let client = self.client.get_or_try_init(async || new_client()).await?;
            let mut answer = client.execute(request.try_into()?).await?;

            let status = answer.status();
            let headers = std::mem::take(answer.headers_mut());
            let mut response = Response::new(answer.bytes().await?.to_vec());
            *response.status_mut() = status;
            *response.headers_mut() = headers;

            Ok(response)
        })
    }
}

fn new_client() -> Result<reqwest::Client, TransportError> {
    // The updater of Tauri also uses ring. Another provider would add a second cryptography library to an
    // application. The provider is deprecated only because it has no post-quantum algorithms.
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let verifier = Verifier::new(provider.clone())?;

    // rustls has only this method for the verifier of the platform. The verifier checks each certificate.
    let tls_config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth();

    // A redirect would send the keys to another address.
    let redirects = redirect::Policy::custom(|attempt| attempt.error("the answer is a redirect"));

    Ok(reqwest::Client::builder()
        .tls_backend_preconfigured(tls_config)
        .redirect(redirects)
        // The clock of the connection pool stops while a Mac or a Linux device sleeps. After a wake, the pool would
        // use a connection that no longer works, and the request would wait for its timeout.
        .pool_max_idle_per_host(0)
        .build()?)
}

#[cfg(test)]
mod tests {
    use std::{error::Error as _, time::Duration};

    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
        time::{sleep, timeout},
    };

    use crate::{
        Error, HttpTransport, LicenseClient, Transport,
        test_server::{PING_BODY, Signing, TEST_KEY_ID, encoded_public_key, test_key},
    };

    async fn ping_a_real_server(
        answer: impl FnOnce(&str) -> String + Send + 'static,
    ) -> Result<crate::Ping, Error> {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                request.push(stream.read_u8().await.unwrap());
            }
            let answer = answer(&String::from_utf8(request).unwrap());
            stream.write_all(answer.as_bytes()).await.unwrap();
        });

        LicenseClient::builder("sfy_pk_test")
            .signing_key(TEST_KEY_ID, encoded_public_key(&test_key(1)))
            .base_url(format!("http://{address}/"))
            .build()
            .unwrap()
            .ping()
            .await
    }

    #[tokio::test]
    async fn the_host_header_and_the_signature_have_the_port() {
        let ping = ping_a_real_server(|request| {
            let header = |name: &str| {
                request
                    .lines()
                    .find_map(|line| {
                        line.split_once(": ")
                            .filter(|(key, _)| key.eq_ignore_ascii_case(name))
                    })
                    .unwrap()
                    .1
                    .to_owned()
            };
            let signed = Signing {
                host: header("host"),
                nonce: header("seatify-nonce"),
                ..Signing::ping()
            }
            .sign();

            let mut answer = format!("HTTP/1.1 200 OK\r\ncontent-length: {}\r\n", PING_BODY.len());
            for (name, value) in signed.headers() {
                answer += &format!("{name}: {}\r\n", value.to_str().unwrap());
            }
            answer + "\r\n" + PING_BODY
        })
        .await
        .unwrap();

        assert_eq!(ping.product.code, "ATLAS");
    }

    #[tokio::test]
    async fn each_request_has_its_own_connection() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (sender, mut connections) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(async move {
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                sender.send(()).unwrap();
                // The connection stays open without another answer, as after a sleep of the device.
                tokio::spawn(async move {
                    let mut request = Vec::new();
                    while !request.ends_with(b"\r\n\r\n") {
                        request.push(stream.read_u8().await.unwrap());
                    }
                    let answer = b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\n\r\n";
                    stream.write_all(answer).await.unwrap();
                    std::future::pending::<()>().await;
                });
            }
        });

        let transport = HttpTransport::new();
        for _ in 0..2 {
            let mut request = http::Request::new(Vec::new());
            *request.uri_mut() = format!("http://{address}/").parse().unwrap();
            timeout(Duration::from_secs(5), transport.send(request))
                .await
                .expect("The request used the old connection.")
                .unwrap();
            // The pool gets a connection back after the end of the answer.
            sleep(Duration::from_millis(50)).await;
        }

        assert_eq!(connections.len(), 2);
        assert!(connections.recv().await.is_some());
    }

    #[tokio::test]
    async fn a_redirect_is_not_followed() {
        let error = ping_a_real_server(|_| {
            "HTTP/1.1 302 Found\r\nlocation: http://127.0.0.1:9/\r\ncontent-length: 0\r\n\r\n"
                .to_owned()
        })
        .await
        .unwrap_err();

        let Error::Network(cause) = &error else {
            panic!("The error is {error:?}.");
        };
        assert!(
            cause.source().unwrap().to_string().contains("redirect"),
            "The cause is {cause:?}."
        );
    }
}
