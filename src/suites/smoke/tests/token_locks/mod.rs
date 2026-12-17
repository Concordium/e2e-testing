mod fund_send_release_cancel;

use super::super::SmokeTest;
use crate::registry::TestRegistry;

pub(super) fn register(registry: &mut TestRegistry<SmokeTest>) {
    registry.group("P11 Token Locks").register(
        "Fund, send, release and cancel a lock",
        SmokeTest {
            required_accounts: 2,
            run: Box::new(|context, accounts| {
                Box::pin(fund_send_release_cancel::run(context, accounts))
            }),
        },
    );
}
