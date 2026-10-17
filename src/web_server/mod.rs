//! Static Web Server source integrated with the normal RustProxy vhost/location pipeline.
//! Web services are reusable configuration resources. Vhosts and locations only reference them.
//!
//! Keep this module as the stable public facade. Configuration, filesystem confinement,
//! HTTP responses, routing, FastCGI/PHP-FPM and request dispatch live in dedicated files.

mod config;
mod fastcgi;
mod filesystem;
mod htaccess;
pub(crate) mod metrics;
mod request;
mod response;
mod routing;
mod security;
mod serve;

pub use config::{
    CacheRule, CompiledService, Hardening, Php, PhpFpmProfile, Precompressed, RewriteRule, Service,
    SymlinkPolicy, SendfileMode,
};
pub use htaccess::Config as HtaccessConfig;
pub use request::RequestContext;
pub use serve::serve;

#[cfg(test)]
mod tests;
