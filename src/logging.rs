//! Bounded live access ring plus optional asynchronous structured-log sinks.
//! Request handling only performs a try-lock/try-send; file/network I/O lives on
//! the background worker and is bounded by a fixed queue.

include!("logging/model.rs");
include!("logging/error_runtime.rs");
include!("logging/format.rs");
include!("logging/runtime.rs");

#[cfg(test)]
include!("logging/tests.rs");
