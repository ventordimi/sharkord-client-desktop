//! A SOCKS5 proxy for a single server.
//!
//! A webview takes its proxy at the start and can not log in to one. So it is
//! given a relay on this computer, which passes everything on to the proxy.
//! The app's own requests to the server take the same way.

use serde::{Deserialize, Serialize};
use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::time::Duration;
use tauri::async_runtime::{self, JoinHandle};
use tokio::io::{copy_bidirectional, AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio::time::timeout;
use url::Url;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const DEFAULT_PORT: u16 = 1080;
const VERSION: u8 = 5;
const NO_LOGIN: u8 = 0;
const LOGIN: u8 = 2;
const CONNECT: u8 = 1;
const FAILED: u8 = 1;
const NOT_SUPPORTED: u8 = 7;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Proxy {
    /// `host:port`
    pub address: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password: String,
}

impl Proxy {
    /// What was typed in, in one form. `socks5://user:password@host:port`
    /// works as an address too.
    pub fn parse(self) -> Option<Proxy> {
        let typed = self.address.trim();
        let text = if typed.contains("://") {
            typed.to_string()
        } else {
            format!("socks5://{typed}")
        };
        let url = Url::parse(&text).ok()?;

        if !matches!(url.scheme(), "socks5" | "socks5h") || !matches!(url.path(), "" | "/") {
            return None;
        }

        let host = url.host_str().filter(|host| !host.is_empty())?;
        let decode = |part: &str| {
            url::form_urlencoded::parse(
                format!("v={}", part.replace('+', "%2B").replace('&', "%26")).as_bytes(),
            )
            .next()
            .map(|(_, value)| value.into_owned())
            .unwrap_or_default()
        };
        let (username, password) = if url.username().is_empty() {
            (self.username, self.password)
        } else {
            (decode(url.username()), decode(url.password().unwrap_or_default()))
        };

        // one byte holds their length
        if username.len() > 255 || password.len() > 255 {
            return None;
        }

        Some(Proxy {
            address: format!("{host}:{}", url.port().unwrap_or(DEFAULT_PORT)),
            username,
            password,
        })
    }

    async fn connect(&self) -> io::Result<TcpStream> {
        let mut stream = TcpStream::connect(&self.address).await?;
        let method = if self.username.is_empty() { NO_LOGIN } else { LOGIN };
        let mut answer = [0; 2];

        stream.set_nodelay(true)?;
        stream.write_all(&[VERSION, 1, method]).await?;
        stream.read_exact(&mut answer).await?;

        if answer != [VERSION, method] {
            return Err(io::Error::other("the proxy wants another kind of login"));
        }

        if method == LOGIN {
            let mut login = vec![1, self.username.len() as u8];

            login.extend(self.username.as_bytes());
            login.push(self.password.len() as u8);
            login.extend(self.password.as_bytes());
            stream.write_all(&login).await?;
            stream.read_exact(&mut answer).await?;

            if answer[1] != 0 {
                return Err(io::Error::other("the proxy does not accept the login"));
            }
        }

        Ok(stream)
    }
}

/// Runs until it is dropped.
pub struct Relay {
    port: u16,
    proxy: watch::Sender<Proxy>,
    task: JoinHandle<()>,
}

impl Relay {
    /// The same port every time if it is free: a browser process that is left
    /// from the last run only accepts the arguments it was started with.
    pub async fn start(name: &str, proxy: Proxy) -> io::Result<Relay> {
        let listener = match TcpListener::bind((Ipv4Addr::LOCALHOST, usual_port(name))).await {
            Ok(listener) => listener,
            Err(_) => TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?,
        };
        let port = listener.local_addr()?.port();
        let (sender, receiver) = watch::channel(proxy);
        let task = async_runtime::spawn(async move {
            loop {
                match listener.accept().await {
                    Ok((client, address)) => {
                        async_runtime::spawn(serve(client, address, receiver.clone()));
                    }
                    Err(error) => {
                        log::warn!("the relay could not accept a connection: {error}");
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                }
            }
        });

        Ok(Relay {
            port,
            proxy: sender,
            task,
        })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// Ends the connections through the old proxy.
    pub fn set(&self, proxy: Proxy) {
        self.proxy.send_if_modified(|current| {
            let is_new = *current != proxy;

            *current = proxy;

            is_new
        });
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn usual_port(name: &str) -> u16 {
    let hash = name.bytes().fold(0x811c_9dc5_u32, |hash, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    });

    20_000 + (hash % 20_000) as u16
}

async fn serve(mut client: TcpStream, address: SocketAddr, mut proxy: watch::Receiver<Proxy>) {
    let current = proxy.borrow_and_update().clone();

    tokio::select! {
        result = pass_on(&mut client, &current) => {
            if let Err(error) = result {
                log::debug!("a connection of {address} through the proxy ended: {error}");
            }
        }
        // another proxy, or the relay is gone
        _ = proxy.changed() => {}
    }
}

async fn pass_on(client: &mut TcpStream, proxy: &Proxy) -> io::Result<()> {
    let request = timeout(CONNECT_TIMEOUT, read_request(client)).await??;
    let mut server = match timeout(CONNECT_TIMEOUT, proxy.connect()).await {
        Ok(Ok(server)) => server,
        result => {
            refuse(client, FAILED).await?;

            return Err(match result {
                Ok(Err(error)) => {
                    log::warn!("no connection to the proxy: {error}");

                    error
                }
                _ => io::ErrorKind::TimedOut.into(),
            });
        }
    };

    // the proxy answers the request itself
    client.set_nodelay(true)?;
    server.write_all(&request).await?;
    copy_bidirectional(client, &mut server).await?;

    Ok(())
}

async fn refuse(client: &mut TcpStream, reason: u8) -> io::Result<()> {
    client.write_all(&[VERSION, reason, 0, 1, 0, 0, 0, 0, 0, 0]).await
}

/// What the browser asks for, byte by byte as it came.
async fn read_request(client: &mut TcpStream) -> io::Result<Vec<u8>> {
    let mut start = [0; 2];

    client.read_exact(&mut start).await?;

    if start[0] != VERSION {
        return Err(io::Error::other("not SOCKS5"));
    }

    let mut methods = vec![0; usize::from(start[1])];

    client.read_exact(&mut methods).await?;
    client.write_all(&[VERSION, NO_LOGIN]).await?;

    let mut request = vec![0; 5];

    client.read_exact(&mut request).await?;

    if request[1] != CONNECT {
        refuse(client, NOT_SUPPORTED).await?;

        return Err(io::Error::other("not a TCP connection"));
    }

    // the address without its first byte, and the port
    let rest = match request[3] {
        1 => 3 + 2,
        3 => usize::from(request[4]) + 2,
        4 => 15 + 2,
        _ => return Err(io::Error::other("an unknown kind of address")),
    };
    let mut address = vec![0; rest];

    client.read_exact(&mut address).await?;
    request.extend(address);

    Ok(request)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(address: &str) -> Proxy {
        Proxy {
            address: address.into(),
            username: "me".into(),
            password: "secret".into(),
        }
    }

    #[test]
    fn reads_addresses() {
        assert_eq!(typed(" 10.0.0.1:9050 ").parse().unwrap(), typed("10.0.0.1:9050"));
        assert_eq!(typed("proxy.dev").parse().unwrap(), typed("proxy.dev:1080"));
        assert_eq!(typed("[::1]:9").parse().unwrap(), typed("[::1]:9"));

        let pasted = typed("socks5://a%40b:p+%3A@x.dev:1").parse().unwrap();

        assert_eq!(
            (pasted.address.as_str(), pasted.username.as_str()),
            ("x.dev:1", "a@b")
        );
        assert_eq!(pasted.password, "p+:");

        for wrong in ["", "http://x.dev:1", "x.dev/path", "a b", "x:99999"] {
            assert_eq!(typed(wrong).parse(), None, "{wrong}");
        }
    }

    /// A proxy that knows one login and answers instead of the target.
    async fn fake_proxy() -> (String, JoinHandle<Vec<u8>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let task = async_runtime::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut hello = [0; 3];
            let mut login = [0; 11];
            let mut request = [0; 12];

            stream.read_exact(&mut hello).await.unwrap();
            stream.write_all(&[5, 2]).await.unwrap();
            stream.read_exact(&mut login).await.unwrap();
            stream.write_all(&[1, 0]).await.unwrap();
            stream.read_exact(&mut request).await.unwrap();
            stream
                .write_all(b"\x05\x00\x00\x01\x00\x00\x00\x00\x00\x00hello")
                .await
                .unwrap();
            let _ = stream.read_u8().await;

            [&hello[..], &login, &request].concat()
        });

        (address, task)
    }

    #[test]
    fn logs_in_and_passes_on() {
        async_runtime::block_on(async {
            let (address, proxy) = fake_proxy().await;
            let relay = Relay::start("test", typed(&address)).await.unwrap();
            let mut client = TcpStream::connect(("127.0.0.1", relay.port())).await.unwrap();
            let request = b"\x05\x01\x00\x03\x05x.dev\x01\xbb";
            let mut answer = [0; 17];

            client.write_all(&[5, 1, 0]).await.unwrap();
            client.write_all(request).await.unwrap();
            client.read_exact(&mut answer).await.unwrap();
            assert_eq!(&answer, b"\x05\x00\x05\x00\x00\x01\x00\x00\x00\x00\x00\x00hello");

            // another proxy ends what goes through this one
            relay.set(typed("127.0.0.1:1"));
            assert_eq!(client.read(&mut answer).await.unwrap_or(0), 0);
            assert_eq!(
                proxy.await.unwrap(),
                [b"\x05\x01\x02\x01\x02me\x06secret", &request[..]].concat()
            );
        });
    }

    #[test]
    fn says_when_the_proxy_is_down() {
        async_runtime::block_on(async {
            let relay = Relay::start("down", typed("127.0.0.1:1")).await.unwrap();
            let mut client = TcpStream::connect(("127.0.0.1", relay.port())).await.unwrap();
            let mut answer = [0; 12];

            client
                .write_all(b"\x05\x01\x00\x05\x01\x00\x01\x01\x02\x03\x04\x00\x50")
                .await
                .unwrap();
            client.read_exact(&mut answer).await.unwrap();
            assert_eq!(answer[..4], [5, 0, 5, 1]);
        });
    }
}
