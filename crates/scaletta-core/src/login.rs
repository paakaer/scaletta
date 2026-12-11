//! The browser login.
//!
//! Spotify does not let a program ask for a password. Instead the user
//! approves the login on Spotify's own website, and Spotify then sends the
//! browser to an address on this computer (the "redirect URI") with a
//! one-time code attached. This module listens on that address, picks up the
//! code and trades it for tokens.

use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::thread::sleep;
use std::time::{Duration, Instant};

use url::{Host, Url};

use crate::auth::Authenticator;
use crate::config::DEFAULT_REDIRECT_URI;
use crate::error::{Error, Result};
use crate::token::{UserToken, unix_now};

/// Runs a whole browser login and returns the tokens.
///
/// `show_url` is called once with the page the user has to open; the
/// function then waits up to `timeout` for the browser to come back.
pub fn login(
    auth: &Authenticator,
    redirect_uri: &str,
    scopes: &[&str],
    timeout: Duration,
    show_url: impl FnOnce(&str),
) -> Result<UserToken> {
    // Start listening before the user sees the link, so the browser cannot
    // arrive at an address nobody is listening on yet.
    let callback = Callback::bind(redirect_uri)?;
    let state = random_state()?;
    let url = auth.authorize_url(redirect_uri, scopes, &state)?;
    show_url(&url);

    let code = callback.wait_for_code(&state, timeout)?;

    // Keep answering for a moment while the code is traded for tokens: the
    // browser may still ask for something after the login page (an icon, a
    // second try at the page). Over an ssh tunnel (`ssh -L`), a request that
    // finds nobody listening makes ssh print "channel 3: open failed:
    // connect failed: Connection refused" into the middle of the next
    // question. `thread::scope` joins the helper before returning, so the
    // port is free again once this function is done.
    std::thread::scope(|scope| {
        scope.spawn(|| callback.linger(AFTERGLOW));
        auth.exchange_code(&code, redirect_uri, unix_now())
    })
}

/// How long the local address keeps answering after the login arrived.
const AFTERGLOW: Duration = Duration::from_secs(1);

/// A random value sent along with the login and expected back unchanged. It
/// proves that the answer belongs to the login this program started.
fn random_state() -> Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes)
        .map_err(|error| Error::Login(format!("no random numbers available: {error}")))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// The local address Spotify sends the browser back to.
struct Callback {
    listener: TcpListener,
    path: String,
}

impl Callback {
    fn bind(redirect_uri: &str) -> Result<Self> {
        let unusable = || {
            Error::Config(format!(
                "redirect_uri {redirect_uri:?} must look like {DEFAULT_REDIRECT_URI}: \
                 plain http, the address 127.0.0.1 and a port"
            ))
        };

        let url = Url::parse(redirect_uri).map_err(|_| unusable())?;
        if url.scheme() != "http" {
            return Err(unusable());
        }
        let ip: IpAddr = match url.host() {
            Some(Host::Ipv4(ip)) if ip.is_loopback() => ip.into(),
            Some(Host::Ipv6(ip)) if ip.is_loopback() => ip.into(),
            _ => return Err(unusable()),
        };
        let port = url.port().ok_or_else(unusable)?;

        let address = SocketAddr::new(ip, port);
        let listener = TcpListener::bind(address).map_err(|error| {
            Error::Login(format!(
                "could not listen on {address}: {error}. Is another login still running?"
            ))
        })?;
        Ok(Callback {
            listener,
            path: url.path().to_string(),
        })
    }

    /// Waits for the browser to arrive with the login code.
    fn wait_for_code(&self, state: &str, timeout: Duration) -> Result<String> {
        let io_problem = |error: std::io::Error| {
            Error::Login(format!("could not wait for the browser: {error}"))
        };

        // Non-blocking, so the loop can give up when the time runs out
        // instead of sitting in `accept` forever.
        self.listener.set_nonblocking(true).map_err(io_problem)?;
        let deadline = Instant::now() + timeout;
        loop {
            match self.listener.accept() {
                Ok((stream, _)) => {
                    if let Some(outcome) = self.handle(&stream, state) {
                        return outcome;
                    }
                }
                Err(error) if error.kind() == ErrorKind::WouldBlock => {
                    if Instant::now() >= deadline {
                        return Err(Error::Login(format!(
                            "nothing arrived from the browser within {} seconds",
                            timeout.as_secs()
                        )));
                    }
                    sleep(Duration::from_millis(50));
                }
                Err(error) => return Err(io_problem(error)),
            }
        }
    }

    /// Answers one request from the browser.
    ///
    /// Returns `None` when the request was not the answer to this login (a
    /// favicon request, a page left open from an earlier attempt), in which
    /// case the caller keeps waiting.
    fn handle(&self, stream: &TcpStream, state: &str) -> Option<Result<String>> {
        let target = read_request_target(stream, Duration::from_secs(5))
            .ok()
            .flatten()?;
        // The target is only a path and query; give it a host so it parses.
        let url = Url::parse(&format!("http://localhost{target}")).ok()?;
        let parameter = |name: &str| {
            url.query_pairs()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.into_owned())
        };

        if url.path() != self.path {
            respond(stream, "404 Not Found", "Nothing here.");
            return None;
        }
        if parameter("state").as_deref() != Some(state) {
            respond(
                stream,
                "400 Bad Request",
                "This page does not belong to the login that is waiting. \
                 Use the newest link shown in the terminal.",
            );
            return None;
        }

        let outcome = match (parameter("error"), parameter("code")) {
            (Some(reason), _) => Err(Error::Login(format!(
                "Spotify answered {reason:?} (access_denied means the request was declined)"
            ))),
            (None, Some(code)) => Ok(code),
            (None, None) => Err(Error::Login(
                "Spotify's answer carried no login code".to_string(),
            )),
        };
        match &outcome {
            Ok(_) => respond(stream, "200 OK", "Logged in. You can close this page."),
            Err(_) => respond(
                stream,
                "400 Bad Request",
                "The login did not work. The terminal has the details.",
            ),
        }
        Some(outcome)
    }

    /// Answers whatever else the browser asks for during `how_long`, after
    /// the login is done. The login page itself is answered as a success
    /// again (a reload must not look like a failure); everything else gets a
    /// 404. Nothing here can change the outcome of the login.
    fn linger(&self, how_long: Duration) {
        let deadline = Instant::now() + how_long;
        while Instant::now() < deadline {
            match self.listener.accept() {
                Ok((stream, _)) => {
                    // A short read timeout: a browser may open a connection
                    // and send nothing, and that must not hold up the login.
                    let target = read_request_target(&stream, Duration::from_millis(500));
                    let path = target
                        .ok()
                        .flatten()
                        .and_then(|target| Url::parse(&format!("http://localhost{target}")).ok())
                        .map(|url| url.path().to_string());
                    if path.as_deref() == Some(self.path.as_str()) {
                        respond(&stream, "200 OK", "Logged in. You can close this page.");
                    } else {
                        respond(&stream, "404 Not Found", "Nothing here.");
                    }
                }
                Err(error) if error.kind() == ErrorKind::WouldBlock => {
                    sleep(Duration::from_millis(20));
                }
                Err(_) => return,
            }
        }
    }
}

/// Reads an HTTP request and returns what it asks for, for example
/// `/callback?code=abc&state=xyz`. Returns `None` if it is not a GET request.
fn read_request_target(stream: &TcpStream, timeout: Duration) -> std::io::Result<Option<String>> {
    // On some systems a connection accepted from a non-blocking listener is
    // non-blocking too; reading is simpler with a plain timeout.
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(timeout))?;
    // `take` caps how much a misbehaving client can make us read.
    let mut reader = BufReader::new(stream).take(16 * 1024);

    let mut request_line = String::new();
    reader.read_line(&mut request_line)?;

    // Read the headers up to the blank line that ends them. Closing a
    // connection with unread input can make the browser discard the answer.
    let mut header = String::new();
    loop {
        header.clear();
        if reader.read_line(&mut header)? == 0 || header.trim_end().is_empty() {
            break;
        }
    }

    // The first line looks like `GET /callback?code=abc HTTP/1.1`.
    let mut words = request_line.split_whitespace();
    Ok(match (words.next(), words.next()) {
        (Some("GET"), Some(target)) => Some(target.to_string()),
        _ => None,
    })
}

/// Sends a small page to the browser. `message` must be fixed text, never
/// something taken from the request, because it is not escaped.
fn respond(mut stream: &TcpStream, status: &str, message: &'static str) {
    let body = format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>scaletta</title>\
         <link rel=\"icon\" href=\"data:,\"></head>\
         <body style=\"font-family: sans-serif; margin: 3em\"><h1>scaletta</h1>\
         <p>{message}</p></body></html>"
    );
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    // The browser may already be gone. The login result does not depend on
    // this page arriving, so a failure here is ignored.
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.flush();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::tests::{BASIC, spotify_config};
    use std::thread;

    /// A port nothing is listening on right now.
    fn free_port() -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    }

    fn redirect_uri(port: u16) -> String {
        format!("http://127.0.0.1:{port}/callback")
    }

    /// Plays the browser: requests `target` and returns the whole answer.
    fn browser(port: u16, target: &str) -> String {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(
            stream,
            "GET {target} HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: */*\r\n\r\n"
        )
        .unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        answer
    }

    const WAIT: Duration = Duration::from_secs(10);

    #[test]
    fn returns_the_code_spotify_sends_back() {
        let port = free_port();
        let callback = Callback::bind(&redirect_uri(port)).unwrap();
        let visit = thread::spawn(move || browser(port, "/callback?code=the-code&state=s1"));

        assert_eq!(callback.wait_for_code("s1", WAIT).unwrap(), "the-code");
        let answer = visit.join().unwrap();
        assert!(answer.starts_with("HTTP/1.1 200 OK"), "{answer}");
        assert!(answer.contains("Logged in"), "{answer}");
    }

    #[test]
    fn keeps_waiting_through_unrelated_requests() {
        let port = free_port();
        let callback = Callback::bind(&redirect_uri(port)).unwrap();
        let visits = thread::spawn(move || {
            [
                browser(port, "/favicon.ico"),
                browser(port, "/callback?code=stale&state=from-an-older-attempt"),
                browser(port, "/callback?code=fresh&state=s1"),
            ]
        });

        assert_eq!(callback.wait_for_code("s1", WAIT).unwrap(), "fresh");
        let [favicon, stale, fresh] = visits.join().unwrap();
        assert!(favicon.starts_with("HTTP/1.1 404"), "{favicon}");
        assert!(stale.starts_with("HTTP/1.1 400"), "{stale}");
        assert!(fresh.starts_with("HTTP/1.1 200"), "{fresh}");
    }

    #[test]
    fn a_declined_login_is_an_error() {
        let port = free_port();
        let callback = Callback::bind(&redirect_uri(port)).unwrap();
        let visit = thread::spawn(move || browser(port, "/callback?error=access_denied&state=s1"));

        let error = callback.wait_for_code("s1", WAIT).unwrap_err();
        assert!(error.to_string().contains("access_denied"), "{error}");
        let answer = visit.join().unwrap();
        assert!(answer.starts_with("HTTP/1.1 400"), "{answer}");
        // Text from the request is never copied into the page.
        assert!(!answer.contains("access_denied"), "{answer}");
    }

    #[test]
    fn gives_up_when_the_time_runs_out() {
        let callback = Callback::bind(&redirect_uri(free_port())).unwrap();
        let error = callback
            .wait_for_code("s1", Duration::from_millis(120))
            .unwrap_err();
        assert!(error.to_string().contains("nothing arrived"), "{error}");
    }

    #[test]
    fn refuses_addresses_it_cannot_listen_on() {
        for address in [
            "https://127.0.0.1:8888/callback",
            "http://localhost:8888/callback",
            "http://example.com:8888/callback",
            "http://127.0.0.1/callback",
            "not a url",
        ] {
            let error = Callback::bind(address).err().expect(address);
            assert!(matches!(error, Error::Config(_)), "{address}: {error}");
        }
    }

    #[test]
    fn states_are_long_and_differ_each_time() {
        let first = random_state().unwrap();
        let second = random_state().unwrap();
        assert_eq!(first.len(), 32);
        assert!(first.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(first, second);
    }

    /// The whole round trip against a fake Spotify: link shown, browser comes
    /// back with a code, code is exchanged for tokens.
    #[test]
    fn login_goes_from_link_to_tokens() {
        let mut accounts = mockito::Server::new();
        let exchange = accounts
            .mock("POST", "/api/token")
            .match_header("authorization", BASIC)
            .match_body(mockito::Matcher::UrlEncoded("code".into(), "the-code".into()))
            .with_body(r#"{"access_token":"A","expires_in":3600,"refresh_token":"R","scope":"user-top-read"}"#)
            .create();
        let auth = Authenticator::new(&spotify_config()).with_accounts_url(accounts.url());
        let port = free_port();

        let mut visit = None;
        let token = login(
            &auth,
            &redirect_uri(port),
            &["user-top-read"],
            WAIT,
            |link| {
                // Do what Spotify would: send the browser back with the same state.
                let link = Url::parse(link).unwrap();
                let state = link
                    .query_pairs()
                    .find(|(key, _)| key == "state")
                    .map(|(_, value)| value.into_owned())
                    .unwrap();
                visit = Some(thread::spawn(move || {
                    browser(port, &format!("/callback?code=the-code&state={state}"))
                }));
            },
        )
        .unwrap();

        exchange.assert();
        assert_eq!(token.access_token, "A");
        assert_eq!(token.refresh_token, "R");
        assert_eq!(token.scopes, ["user-top-read"]);
        assert!(visit.unwrap().join().unwrap().starts_with("HTTP/1.1 200"));
    }

    /// After the login, the address still answers for a moment, so a late
    /// request (an icon, a reload) through an ssh tunnel finds someone there.
    #[test]
    fn keeps_answering_briefly_after_the_login() {
        let port = free_port();
        let callback = Callback::bind(&redirect_uri(port)).unwrap();
        callback.listener.set_nonblocking(true).unwrap();
        let visits = thread::spawn(move || {
            [
                browser(port, "/favicon.ico"),
                browser(port, "/callback?code=the-code&state=s1"),
            ]
        });

        callback.linger(Duration::from_millis(500));
        let [favicon, reload] = visits.join().unwrap();
        assert!(favicon.starts_with("HTTP/1.1 404"), "{favicon}");
        assert!(reload.starts_with("HTTP/1.1 200"), "{reload}");
        assert!(reload.contains("Logged in"), "{reload}");
    }

    #[test]
    fn pages_tell_the_browser_not_to_fetch_an_icon() {
        let port = free_port();
        let callback = Callback::bind(&redirect_uri(port)).unwrap();
        let visit = thread::spawn(move || browser(port, "/callback?code=c&state=s1"));
        callback.wait_for_code("s1", WAIT).unwrap();
        let answer = visit.join().unwrap();
        assert!(
            answer.contains(r#"<link rel="icon" href="data:,">"#),
            "{answer}"
        );
    }
}
