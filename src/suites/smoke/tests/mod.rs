//! Independent end-to-end tests run concurrently against the live private chain.

use super::SmokeTest;
use crate::registry::TestRegistry;
use concordium_rust_sdk::types::ProtocolVersion;

mod accounts;
mod finalisation;
mod health;
mod token_admin_roles;
mod token_locks;
mod transfers;

/// Register checks in report order.
pub fn register(protocol: ProtocolVersion) -> TestRegistry<SmokeTest> {
    let mut registry = TestRegistry::default();
    health::register(&mut registry);
    accounts::register(&mut registry);
    transfers::register(&mut registry);
    finalisation::register(&mut registry);
    if protocol >= ProtocolVersion::P11 {
        token_admin_roles::register(&mut registry);
        token_locks::register(&mut registry);
    }
    registry
}
