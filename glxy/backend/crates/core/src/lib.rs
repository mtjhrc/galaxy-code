//! `galaxy-code-core` — minimal TUI configuration and utilities.
//!
//! The agent/session engine lives in the goose backend. This crate only
//! provides the config loader and small helpers the TUI needs.

#![deny(clippy::print_stdout, clippy::print_stderr)]

pub mod config;
pub mod connectors;
