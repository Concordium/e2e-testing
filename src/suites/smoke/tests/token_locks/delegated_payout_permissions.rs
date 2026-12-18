//! A lock's effective grants and recipient restrictions govern finalized payouts.

use super::super::super::TestContext;
use super::{
    fund_send_release_cancel::{account, submit},
    support::{FundedLock, rejection},
};
use crate::fixture::genesis::GenesisAccount;
use anyhow::{Context, Result, ensure};
use concordium_rust_sdk::{
    base::{
        protocol_level_locks::{LockCapability, LockRecipients},
        protocol_level_tokens::operations as lock_ops,
    },
    protocol_level_tokens::LockConfig,
    types::RejectReason,
    v2::Upward,
};
use futures_util::TryStreamExt;

pub(super) async fn run(context: &TestContext, accounts: Vec<GenesisAccount>) -> Result<()> {
    let [a, operator, b, c] = accounts.as_slice() else {
        anyhow::bail!("Expected four accounts for delegated payout permissions");
    };
    let mut client = context.validator_node.connect().await?;
    let (block, lock) = FundedLock::create(
        &mut client,
        context,
        "E2E-LOCK-GRANTS".parse()?,
        a,
        operator,
        b,
    )
    .await?;
    let grants: Vec<_> = client
        .get_locks_by_grant_account(&operator.address.into(), block)
        .await?
        .response
        .try_collect()
        .await?;
    let [grant] = grants.as_slice() else {
        anyhow::bail!("Expected exactly one lock for the operator: {grants:?}");
    };
    ensure!(
        grant.lock_id == lock.id,
        "Unexpected lock returned for the operator: {grant:?}"
    );
    let decoded = grant.decode_lock_config()?;
    let Some(LockConfig::V0(config)) = decoded.as_known() else {
        anyhow::bail!("Unexpected grant configuration: {decoded:?}");
    };
    ensure!(
        config.recipients == LockRecipients::Limited(vec![b.address.into()])
            && config.roles.len() == 2
            && config
                .roles
                .iter()
                .any(|grant| grant.account.address == operator.address
                    && grant.roles == [Upward::Known(LockCapability::Send)])
            && config
                .roles
                .iter()
                .any(|grant| grant.account.address == a.address
                    && grant.roles.len() == 2
                    && grant.roles.contains(&Upward::Known(LockCapability::Fund))
                    && grant.roles.contains(&Upward::Known(LockCapability::Cancel))),
        "Wrong effective lock grants: {config:?}"
    );
    let recipient_grants: Vec<_> = client
        .get_locks_by_grant_account(&b.address.into(), block)
        .await?
        .response
        .try_collect()
        .await?;
    ensure!(
        recipient_grants.is_empty(),
        "Recipient-only account returned in grant lookup: {recipient_grants:?}"
    );

    let payout = lock.payout_to(b);
    let (block, receipt) = submit(
        &mut client,
        a,
        std::slice::from_ref(&payout),
        "lock-funder-send",
    )
    .await?;
    ensure!(
        matches!(rejection(&receipt)?, RejectReason::LockSendNotAuthorized { details }
        if details.lock_id == lock.id && details.account == a.address),
        "Wrong funder send rejection: {receipt:?}"
    );
    lock.check_balances(&mut client, block, 0)
        .await
        .context("After rejected funder send")?;

    let (block, receipt) = submit(
        &mut client,
        operator,
        &[lock_ops::cancel_lock(lock.id.clone(), 1, None)],
        "lock-operator-cancel",
    )
    .await?;
    ensure!(
        matches!(rejection(&receipt)?, RejectReason::LockCancelNotAuthorized { details }
        if details.lock_id == lock.id && details.account == operator.address),
        "Wrong operator cancel rejection: {receipt:?}"
    );
    lock.check_balances(&mut client, block, 0)
        .await
        .context("After rejected operator cancel")?;

    account(
        &mut client,
        block,
        c,
        &lock.token,
        Some(lock.id.clone()),
        0,
        0,
        0,
    )
    .await?;
    let (block, receipt) = submit(
        &mut client,
        operator,
        &[lock.payout_to(c)],
        "lock-outside-recipient",
    )
    .await?;
    ensure!(
        matches!(rejection(&receipt)?, RejectReason::LockRecipientNotPermitted { details }
        if details.lock_id == lock.id && details.account == c.address),
        "Wrong outside recipient rejection: {receipt:?}"
    );
    lock.check_balances(&mut client, block, 0)
        .await
        .context("After rejected payout to outside recipient")?;
    account(
        &mut client,
        block,
        c,
        &lock.token,
        Some(lock.id.clone()),
        0,
        0,
        0,
    )
    .await?;

    let (block, receipt) =
        submit(&mut client, operator, &[payout], "lock-delegated-payout").await?;
    lock.check_payout(&receipt)?;
    lock.check_balances(&mut client, block, 10)
        .await
        .context("After successful delegated payout")
}
