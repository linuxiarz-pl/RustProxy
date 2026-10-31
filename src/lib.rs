// Boundary/runtime helpers intentionally keep explicit typed parameters; Clippy's
// argument-count threshold is stylistic and does not improve these call sites.
#![allow(clippy::too_many_arguments)]
#![cfg_attr(test, allow(clippy::field_reassign_with_default))]

pub mod acl;
pub mod acme;
pub mod admin;
#[path = "auth/mod.rs"]
pub mod auth;
pub mod backup;
pub mod basic_auth;
pub mod config;
pub mod db;
pub mod demo;
pub mod headers;
pub mod logging;
pub mod metrics;
pub mod not_found;
pub mod proxy;
pub mod runtime;
pub mod server;
pub mod tls;
pub mod traffic;
pub mod update_check;
pub mod upstream;
pub mod user_agent;

pub mod cache;
pub mod compression;
pub mod diagnostics;
pub mod docker;
pub mod pages;
pub mod settings;
pub mod stream;
pub mod system_stats;
pub mod transform;

pub mod auth_provider;
pub mod authelia;
pub mod authentik;
pub mod balance;
pub mod forward_auth;
pub mod forwarding;
pub mod geoip;
pub mod http3;
pub mod oidc;
pub mod secret_store;
pub mod security;
pub mod tinyauth;
pub mod vhost;
pub mod web_server;

pub mod prometheus;
pub mod rate_limit;
pub mod redirect;
