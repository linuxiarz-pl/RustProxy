//! Bounded, conservative shared two-tier cache. Fresh objects live in a fast RAM
//! hot tier; optionally, idle/LRU objects are persisted in a bounded cold tier.
//! Bodies are streamed while a bounded copy is collected; only complete successful
//! bodies are published. The implementation is split by responsibility so storage,
//! policy and streaming-fill code can be reviewed independently.

include!("model.rs");
include!("stats.rs");
include!("lifecycle.rs");
include!("cold.rs");
include!("dashboard.rs");
include!("tickets.rs");
include!("collapse.rs");
include!("range.rs");
include!("invalidation.rs");
include!("lookup.rs");
include!("policy.rs");
include!("fill.rs");
include!("tests.rs");
