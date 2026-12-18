//! A PLT pause blocks an otherwise authorized lock payout until unpaused.

use super::super::super::TestContext;
use super::{
    fund_send_release_cancel::submit,
    support::{FundedLock, rejection},
};
use crate::{fixture::genesis::GenesisAccount, operations};
use anyhow::{Context, Result, ensure};
use concordium_rust_sdk::{
    base::protocol_level_tokens::{TokenModuleRejectReason, token_operations},
    types::RejectReason,
};

pub(super) async fn run(context: &TestContext, accounts: Vec<GenesisAccount>) -> Result<()> {
    let [a, operator, b] = accounts.as_slice() else {
        anyhow::bail!("Expected three accounts for payout while paused");
    };
    let mut client = context.validator_node.connect().await?;
    let (_, lock) = FundedLock::create(
        &mut client,
        context,
        "E2E-LOCK-PAUSE".parse()?,
        a,
        operator,
        b,
    )
    .await?;
    let (paused_at, receipt) = operations::update_token(
        &mut client,
        a,
        &lock.token,
        [token_operations::pause()].into_iter().collect(),
        "lock-payout-pause",
    )
    .await?;
    ensure!(
        receipt.is_success().as_known() == Some(&true),
        "Pause failed: {receipt:?}"
    );
    ensure!(
        client
            .get_token_info(lock.token.clone(), paused_at)
            .await?
            .response
            .token_state
            .decode_module_state()?
            .paused
            == Some(true),
        "Token was not paused"
    );
    lock.check_balances(&mut client, paused_at, 0).await?;

    let payout = lock.payout_to(b);
    let (block, receipt) = submit(
        &mut client,
        operator,
        std::slice::from_ref(&payout),
        "lock-payout-while-paused",
    )
    .await?;
    let RejectReason::TokenUpdateTransactionFailed { reject_reason } = rejection(&receipt)? else {
        anyhow::bail!("Expected rejected token transfer while paused: {receipt:?}");
    };
    ensure!(
        reject_reason.token_id == lock.token
            && matches!(
                reject_reason.decode_reject_reason()?.as_known(),
                Some(TokenModuleRejectReason::OperationNotPermitted(reason))
                    if reason.index == 0 && reason.address.is_none()
                        && reason.reason.as_deref() == Some("token operation transfer is paused")
            ),
        "Wrong paused payout rejection: {receipt:?}"
    );
    lock.check_balances(&mut client, block, 0)
        .await
        .context("After rejected paused payout")?;

    let (unpaused_at, receipt) = operations::update_token(
        &mut client,
        a,
        &lock.token,
        [token_operations::unpause()].into_iter().collect(),
        "lock-payout-unpause",
    )
    .await?;
    ensure!(
        receipt.is_success().as_known() == Some(&true),
        "Unpause failed: {receipt:?}"
    );
    ensure!(
        client
            .get_token_info(lock.token.clone(), unpaused_at)
            .await?
            .response
            .token_state
            .decode_module_state()?
            .paused
            == Some(false),
        "Token remained paused"
    );
    let (block, receipt) = submit(
        &mut client,
        operator,
        &[payout],
        "lock-payout-after-unpause",
    )
    .await?;
    lock.check_payout(&receipt)?;
    lock.check_balances(&mut client, block, 10)
        .await
        .context("After successful payout following unpause")
}
