mod protected;
include!("config/model.rs");
include!("config/snapshot.rs");
include!("config/internal_routing.rs");
include!("config/backend.rs");
include!("config/routing.rs");
include!("config/compile.rs");

#[cfg(test)]
include!("config/tests.rs");

#[cfg(test)]
include!("config/route_policy_tests.rs");
#[cfg(test)]
include!("config/transport_tests.rs");
#[cfg(test)]
include!("config/routing_conditions_tests.rs");

#[cfg(test)]
include!("config/http_policy_tests.rs");
