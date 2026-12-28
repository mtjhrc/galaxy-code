use std::net::SocketAddr;
use std::path::PathBuf;

use pretty_assertions::assert_eq;

use super::DEFAULT_LISTEN_URL;
use super::ListenAddress;
use super::parse_listen_url;

#[test]
fn parse_listen_url_accepts_default_websocket_url() {
    let addr = parse_listen_url(DEFAULT_LISTEN_URL).expect("default listen URL should parse");
    assert_eq!(
        addr,
        ListenAddress::WebSocket(
            "127.0.0.1:0"
                .parse::<SocketAddr>()
                .expect("valid socket address")
        )
    );
}

#[test]
fn parse_listen_url_accepts_websocket_url() {
    let addr = parse_listen_url("ws://127.0.0.1:1234").expect("websocket listen URL should parse");
    assert_eq!(
        addr,
        ListenAddress::WebSocket(
            "127.0.0.1:1234"
                .parse::<SocketAddr>()
                .expect("valid socket address")
        )
    );
}

#[test]
fn parse_listen_url_accepts_unix_url() {
    let addr = parse_listen_url("unix:///tmp/exec.sock").expect("unix listen URL should parse");
    assert_eq!(addr, ListenAddress::Unix(PathBuf::from("/tmp/exec.sock")));
}

#[test]
fn parse_listen_url_rejects_invalid_websocket_url() {
    let err = parse_listen_url("ws://localhost:1234")
        .expect_err("hostname bind address should be rejected");
    assert_eq!(
        err.to_string(),
        "invalid websocket --listen URL `ws://localhost:1234`; expected `ws://IP:PORT`"
    );
}

#[test]
fn parse_listen_url_rejects_unsupported_url() {
    let err =
        parse_listen_url("http://127.0.0.1:1234").expect_err("unsupported scheme should fail");
    assert_eq!(
        err.to_string(),
        "unsupported --listen URL `http://127.0.0.1:1234`; expected `stdio://`, `ws://IP:PORT` or `unix:///path`"
    );
}
