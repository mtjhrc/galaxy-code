//! Test-only helpers for this crate's unit and integration tests.
//!
//! Production code should not depend on this module. The helpers are
//! compiled into the crate rather than hidden behind a feature so the
//! integration tests in `tests/` can use them without building a second
//! permutation of the crate.

use std::net::TcpListener;
use std::sync::OnceLock;

/// Whether this environment can bind localhost TCP listeners. Tests that
/// start a mock server skip themselves when it cannot.
pub fn localhost_networking_available() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| TcpListener::bind("127.0.0.1:0").is_ok())
}

/// Skip the calling test when localhost TCP listeners are unavailable.
/// With an argument, return that value instead of `()`.
///
/// Exported at the crate root like any `#[macro_export]` macro; import it
/// with `use galaxy_code_login::skip_if_no_network;`.
#[macro_export]
macro_rules! skip_if_no_network {
    () => {{
        if !$crate::test_support::localhost_networking_available() {
            println!("Skipping test because localhost TCP listeners are unavailable.");
            return;
        }
    }};
    ($return_value:expr $(,)?) => {{
        if !$crate::test_support::localhost_networking_available() {
            println!("Skipping test because localhost TCP listeners are unavailable.");
            return $return_value;
        }
    }};
}
