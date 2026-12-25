mod config;
mod fastcgi;
#[cfg(unix)]
pub(crate) mod file_cache;
mod filesystem;
mod htaccess;
pub(crate) mod metrics;
mod request;
mod response;
mod routing;
mod security;
mod serve;

pub use config::{
    CacheRule, CompiledService, FastCgiHandler, FileCacheMode, Hardening, InternalLocation, Php, PhpFpmProfile,
    Precompressed,
    RewriteRule, SendfileMode, Service, SymlinkPolicy,
};
pub use htaccess::Config as HtaccessConfig;
pub use request::RequestContext;
pub use serve::serve;

#[cfg(test)]
mod tests;
