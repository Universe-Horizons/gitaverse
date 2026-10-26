//! The `CONNECT` tunnel of [`OsHttpClient`](super::OsHttpClient) through an `http://` proxy.
//!
//! ureq's own proxy support sends the proxy URL's user info as it is written: a percent-encoded
//! password (`p%40ss`) reaches the proxy still encoded, and characters the `http` crate refuses
//! in an authority (space, `"`, `\`, non-ASCII) cannot be sent at all. undici, the TypeScript
//! client's dispatcher, percent-decodes both parts first (`decodeURIComponent`). So the client
//! tunnels itself, with ureq's public connector and resolver seams:
//!
//! - [`ProxyResolver`] resolves the proxy's address for every target, so the target's name is
//!   resolved by the proxy (as with undici and ureq's own `CONNECT` support);
//! - [`TunnelConnector`] opens TCP to the proxy, sends `CONNECT host:port` with the decoded
//!   credentials and hands the established tunnel to the TLS connector of the chain.

use std::fmt;

use ureq::config::Config;
use ureq::http::Uri;
use ureq::unversioned::resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::{
    ConnectionDetails, Connector, Either, NextTimeout, RustlsConnector, TcpConnector, Transport,
};
use url::Url;

/// The largest `CONNECT` response head accepted from a proxy.
const MAX_RESPONSE_HEAD: usize = 16 * 1024;

/// A configured `http://` proxy: its address and the `Proxy-Authorization` value.
pub(super) struct Tunnel {
    /// `http://host:port` of the proxy, what [`ProxyResolver`] resolves.
    proxy: Uri,
    /// `Basic base64(user:password)`, both parts percent-decoded.
    authorization: Option<String>,
}

impl Tunnel {
    /// The tunnel of the parsed `http://` proxy URL; `None` when its user info does not
    /// percent-decode to UTF-8 (undici's `decodeURIComponent` throws `URIError` there).
    ///
    /// Credentials are sent only when both the user name and the password are non-empty, as
    /// undici does.
    pub(super) fn new(proxy: &Url) -> Option<Self> {
        let host = proxy.host_str()?;
        let port = proxy.port_or_known_default()?;
        let uri: Uri = format!("http://{host}:{port}").parse().ok()?;
        let user = percent_decode(proxy.username())?;
        let password = percent_decode(proxy.password().unwrap_or_default())?;
        let authorization = (!user.is_empty() && !password.is_empty())
            .then(|| format!("Basic {}", base64(format!("{user}:{password}").as_bytes())));
        Some(Self {
            proxy: uri,
            authorization,
        })
    }

    /// The `Proxy-Authorization` value (for the tests).
    #[cfg(test)]
    pub(super) fn authorization(&self) -> Option<&str> {
        self.authorization.as_deref()
    }

    /// An agent with `config` (which must carry no ureq proxy) whose every connection goes
    /// through this tunnel.
    pub(super) fn agent(self, config: Config) -> ureq::Agent {
        let resolver = ProxyResolver {
            proxy: self.proxy,
            inner: DefaultResolver::default(),
        };
        let connector = ()
            .chain(TunnelConnector {
                authorization: self.authorization,
            })
            .chain(TcpConnector::default())
            .chain(RustlsConnector::default());
        ureq::Agent::with_parts(config, connector, resolver)
    }
}

/// Resolves the proxy instead of the target: the connection is always to the proxy.
#[derive(Debug)]
struct ProxyResolver {
    proxy: Uri,
    inner: DefaultResolver,
}

impl Resolver for ProxyResolver {
    fn resolve(
        &self,
        _target: &Uri,
        config: &Config,
        timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        self.inner.resolve(&self.proxy, config, timeout)
    }
}

/// Opens the `CONNECT` tunnel to the target (see the module documentation).
struct TunnelConnector {
    authorization: Option<String>,
}

impl fmt::Debug for TunnelConnector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TunnelConnector")
            .field(
                "authorization",
                &self.authorization.as_ref().map(|_| "[redacted]"),
            )
            .finish()
    }
}

impl<In: Transport> Connector<In> for TunnelConnector {
    type Out = Either<In, Box<dyn Transport>>;

    fn connect(
        &self,
        details: &ConnectionDetails<'_>,
        chained: Option<In>,
    ) -> Result<Option<Self::Out>, ureq::Error> {
        if let Some(transport) = chained {
            return Ok(Some(Either::A(transport)));
        }
        let target = target_authority(details.uri)?;
        // `details.addrs` are the proxy's addresses (`ProxyResolver`).
        let Some(tcp) = TcpConnector::default().connect(details, None::<()>)? else {
            return Err(ureq::Error::ConnectionFailed);
        };
        let mut transport: Box<dyn Transport> = Box::new(tcp);
        let mut head = format!(
            "CONNECT {target} HTTP/1.1\r\nHost: {target}\r\nProxy-Connection: Keep-Alive\r\n"
        );
        if let Some(authorization) = &self.authorization {
            head.push_str("Proxy-Authorization: ");
            head.push_str(authorization);
            head.push_str("\r\n");
        }
        head.push_str("\r\n");
        write_all(transport.as_mut(), head.as_bytes(), details.timeout)?;
        read_established(transport.as_mut(), details.timeout)?;
        // The tunnel is plain TCP to the target: the next connector adds TLS for `https`.
        Ok(Some(Either::B(transport)))
    }
}

/// `host:port` of the request target (IPv6 hosts keep their brackets).
fn target_authority(uri: &Uri) -> Result<String, ureq::Error> {
    let host = uri
        .host()
        .ok_or_else(|| ureq::Error::BadUri(uri.to_string()))?;
    let port = match (uri.port_u16(), uri.scheme_str()) {
        (Some(port), _) => port,
        (None, Some("https")) => 443,
        (None, Some("http")) => 80,
        _ => return Err(ureq::Error::BadUri(uri.to_string())),
    };
    Ok(format!("{host}:{port}"))
}

fn write_all(
    transport: &mut dyn Transport,
    mut bytes: &[u8],
    timeout: NextTimeout,
) -> Result<(), ureq::Error> {
    while !bytes.is_empty() {
        let output = transport.buffers().output();
        let n = output.len().min(bytes.len());
        let (now, rest) = bytes.split_at(n);
        match output.get_mut(..n) {
            Some(slot) if n > 0 => slot.copy_from_slice(now),
            _ => return Err(ureq::Error::ConnectionFailed),
        }
        transport.transmit_output(n, timeout)?;
        bytes = rest;
    }
    Ok(())
}

/// Reads the proxy's response head; only `200` establishes the tunnel (as in undici and ureq).
fn read_established(
    transport: &mut dyn Transport,
    timeout: NextTimeout,
) -> Result<(), ureq::Error> {
    loop {
        let input = transport.buffers().input();
        if let Some(end) = input.windows(4).position(|w| w == b"\r\n\r\n") {
            let status = input
                .get(..end)
                .and_then(|head| head.split(|b| *b == b'\n').next())
                .and_then(|line| std::str::from_utf8(line).ok())
                .and_then(|line| line.split_whitespace().nth(1))
                .and_then(|code| code.parse::<u16>().ok());
            transport.buffers().input_consume(end + 4);
            return match status {
                Some(200) => Ok(()),
                Some(code) => Err(ureq::Error::ConnectProxyFailed(format!(
                    "proxy server responded {code}"
                ))),
                None => Err(ureq::Error::ConnectProxyFailed(
                    "malformed proxy response".to_owned(),
                )),
            };
        }
        if input.len() > MAX_RESPONSE_HEAD {
            return Err(ureq::Error::ConnectProxyFailed(
                "proxy response head too large".to_owned(),
            ));
        }
        if !transport.await_input(timeout)? {
            return Err(ureq::Error::ConnectProxyFailed(
                "proxy server did not respond".to_owned(),
            ));
        }
    }
}

/// `decodeURIComponent`: every `%XX` becomes its byte; a malformed escape or a result that is
/// not UTF-8 is `None`.
pub(super) fn percent_decode(text: &str) -> Option<String> {
    fn hex(b: u8) -> Option<u8> {
        char::from(b)
            .to_digit(16)
            .and_then(|d| u8::try_from(d).ok())
    }
    let mut out = Vec::with_capacity(text.len());
    let mut bytes = text.bytes();
    while let Some(b) = bytes.next() {
        if b == b'%' {
            let hi = hex(bytes.next()?)?;
            let lo = hex(bytes.next()?)?;
            out.push((hi << 4) | lo);
        } else {
            out.push(b);
        }
    }
    String::from_utf8(out).ok()
}

/// Standard base64 with padding (RFC 4648 §4), as `Buffer.toString('base64')`.
pub(super) fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let symbol =
        |index: u32| char::from(ALPHABET.get((index & 63) as usize).copied().unwrap_or(b'='));
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = u32::from(chunk.first().copied().unwrap_or(0));
        let b1 = u32::from(chunk.get(1).copied().unwrap_or(0));
        let b2 = u32::from(chunk.get(2).copied().unwrap_or(0));
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(symbol(n >> 18));
        out.push(symbol(n >> 12));
        out.push(if chunk.len() > 1 { symbol(n >> 6) } else { '=' });
        out.push(if chunk.len() > 2 { symbol(n) } else { '=' });
    }
    out
}
