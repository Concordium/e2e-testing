mod delegated_payout_permissions;
mod fund_send_release_cancel;
mod payout_while_token_paused;
mod support;

use super::super::SmokeTest;
use crate::registry::TestRegistry;

pub(super) fn register(registry: &mut TestRegistry<SmokeTest>) {
    let mut group = registry.group("P11 Token Locks");
    group.register(
        "Fund, send, release and cancel a lock",
        SmokeTest {
            required_accounts: 2,
            run: Box::new(|context, accounts| {
                Box::pin(fund_send_release_cancel::run(context, accounts))
            }),
        },
    );
    group.register(
        "Enforce delegated payout permissions and discover locks by grant account",
        SmokeTest {
            required_accounts: 4,
            run: Box::new(|context, accounts| {
                Box::pin(delegated_payout_permissions::run(context, accounts))
            }),
        },
    );
    group.register(
        "Reject authorized lock payout while its token is paused, then retry after unpause",
        SmokeTest {
            required_accounts: 3,
            run: Box::new(|context, accounts| {
                Box::pin(payout_while_token_paused::run(context, accounts))
            }),
        },
    );
}
