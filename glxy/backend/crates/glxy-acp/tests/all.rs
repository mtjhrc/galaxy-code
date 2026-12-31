#![recursion_limit = "256"]

#[allow(dead_code)]
mod common_tests;

#[path = "custom_requests_test.rs"]
mod custom_requests_test;

#[path = "provider_test.rs"]
mod provider_test;

#[path = "server_test.rs"]
mod server_test;
mod team_test;
