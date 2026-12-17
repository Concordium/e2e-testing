//! P11 lock lifecycle and spendability through finalized transactions.

use super::super::super::TestContext;
use crate::{fixture::genesis::GenesisAccount, operations};
use anyhow::{Context, Result, ensure};
use concordium_rust_sdk::{
    base::{
        common::{cbor::cbor_encode, types::TransactionTime},
        protocol_level_locks::{
            LockCreateConfig, LockId, LockRecipients, SimpleLockConfigCapability,
            SimpleLockConfigRoles, SimpleLockConfigV0,
        },
        protocol_level_tokens::{
            MetadataUrl, OperationInput, TokenAmount, TokenHolder, TokenId,
            TokenModuleInitializationParameters, TokenModuleRejectReason, operations as lock_ops,
            token_operations,
        },
        updates::CreatePlt,
    },
    protocol_level_tokens::{LockEvent, OperationEvent, TokenEventDetails},
    types::{
        AccountTransactionEffects, BlockItemSummary, RejectReason,
        hashes::BlockHash,
        transactions::{BlockItem, send},
    },
    v2::{BlockIdentifier, Client},
};
use futures_util::TryStreamExt;

fn amount(value: u64) -> TokenAmount {
    TokenAmount::from_raw(value, 0)
}

pub(super) async fn run(context: &TestContext, accounts: Vec<GenesisAccount>) -> Result<()> {
    let a = &accounts[0];
    let b = &accounts[1];
    let mut client = context.validator_node.connect().await?;
    let id: TokenId = "E2E-LOCK-LIFECYCLE".parse()?;
    let params = TokenModuleInitializationParameters {
        name: Some("Lock lifecycle".into()),
        metadata: Some(MetadataUrl {
            url: "https://example.invalid/original".into(),
            checksum_sha_256: None,
            additional: Default::default(),
        }),
        governance_account: Some(a.address.into()),
        allow_list: Some(false),
        deny_list: Some(false),
        initial_supply: None,
        mintable: Some(true),
        burnable: Some(false),
    };
    let (_, created) = {
        let keys = context.governance.lock().await;
        operations::create_token(
            &mut client,
            &keys,
            CreatePlt {
                token_id: id.clone(),
                token_module: operations::TOKEN_MODULE.parse()?,
                decimals: 0,
                initialization_parameters: cbor_encode(&params).into(),
            },
        )
        .await
        .context("Token creation transaction failed")?
    };
    ensure!(
        created.is_success().as_known() == Some(&true),
        "Token creation failed: {created:?}"
    );
    let (block, minted) = operations::update_token(
        &mut client,
        a,
        &id,
        [token_operations::mint_tokens(amount(100))]
            .into_iter()
            .collect(),
        "lock-mint",
    )
    .await
    .context("lock-mint transaction failed")?;
    ensure!(
        minted.is_success().as_known() == Some(&true),
        "Mint failed: {minted:?}"
    );
    account(&mut client, block, a, &id, None, 100, 100, 0).await?;
    account(&mut client, block, b, &id, None, 0, 0, 0).await?;

    let index = client
        .get_account_info(&a.address.into(), BlockIdentifier::LastFinal)
        .await?
        .response
        .account_index;
    let nonce = client
        .get_next_account_sequence_number(&a.address)
        .await?
        .nonce;
    let predicted = LockId::new(index, nonce, 0);
    let config = LockCreateConfig::SimpleV0(SimpleLockConfigV0 {
        recipients: LockRecipients::Limited(vec![b.address.into()]),
        holders: vec![a.address.into()],
        expiry: TransactionTime::hours_after(1),
        roles: vec![SimpleLockConfigRoles {
            account: a.address.into(),
            roles: vec![
                SimpleLockConfigCapability::Send,
                SimpleLockConfigCapability::Release,
                SimpleLockConfigCapability::Cancel,
            ],
        }],
        tokens: vec![id.clone()],
        metadata: None,
    });
    let tx = send::operations(
        &a.account_keys,
        a.address,
        nonce,
        operations::expiry(),
        &[
            lock_ops::create_lock(config),
            lock_ops::fund_lock(id.clone(), predicted.clone(), amount(30), None),
        ],
    );
    let (block, receipt) = operations::submit_receipt(
        &mut client,
        BlockItem::AccountTransaction(tx),
        "lock-create-fund",
    )
    .await
    .context("lock-create-fund transaction failed")?;
    let creation_events = events(&receipt)?;
    let created_id = creation_events
        .iter()
        .find_map(|e| match e.as_known() {
            Some(OperationEvent::Lock(LockEvent::Create(e))) => Some(e.lock_id.clone()),
            _ => None,
        })
        .context("Missing lock creation effect")?;
    ensure!(created_id == predicted, "Unexpected lock ID");
    ensure!(
        creation_events.iter().any(|event| matches!(
            event.as_known(),
            Some(OperationEvent::Lock(LockEvent::LockAmount(e)))
                if e.lock_id == created_id
                    && e.token_id == id
                    && e.token_holder == (TokenHolder::Account { address: a.address })
                    && e.amount == amount(30)
        )),
        "Missing funding effect"
    );
    check(
        &mut client,
        block,
        a,
        b,
        &id,
        created_id.clone(),
        100,
        70,
        30,
        0,
    )
    .await?;
    list(&mut client, block, created_id.clone(), true).await?;
    let before_a = client
        .get_account_info(&a.address.into(), block)
        .await?
        .response
        .tokens
        .into_iter()
        .find(|t| t.token_id == id);
    let before_b = client
        .get_account_info(&b.address.into(), block)
        .await?
        .response
        .tokens
        .into_iter()
        .find(|t| t.token_id == id);
    let before_lock = client
        .get_lock_info(created_id.clone(), block)
        .await?
        .response
        .decode_lock_info()?;
    let before_token = client
        .get_token_info(id.clone(), block)
        .await?
        .response
        .token_state;

    let (block, receipt) = operations::update_token(
        &mut client,
        a,
        &id,
        [token_operations::transfer_tokens(b.address, amount(100))]
            .into_iter()
            .collect(),
        "lock-insufficient-transfer",
    )
    .await
    .context("lock-insufficient-transfer transaction failed")?;
    let effects = receipt
        .details
        .as_known()
        .and_then(|d| d.as_account_transaction())
        .and_then(|t| t.effects.as_known())
        .context("Missing account effects")?;
    let AccountTransactionEffects::None { reject_reason, .. } = effects else {
        anyhow::bail!("Transfer was not rejected: {receipt:?}")
    };
    let Some(RejectReason::TokenUpdateTransactionFailed { reject_reason }) =
        reject_reason.as_known()
    else {
        anyhow::bail!("Wrong transfer rejection: {receipt:?}")
    };
    ensure!(
        reject_reason.token_id == id
            && matches!(
                reject_reason.decode_reject_reason()?.as_known(),
                Some(TokenModuleRejectReason::TokenBalanceInsufficient(_))
            ),
        "Wrong transfer rejection: {receipt:?}"
    );
    let after_a = client
        .get_account_info(&a.address.into(), block)
        .await?
        .response
        .tokens
        .into_iter()
        .find(|t| t.token_id == id);
    let after_b = client
        .get_account_info(&b.address.into(), block)
        .await?
        .response
        .tokens
        .into_iter()
        .find(|t| t.token_id == id);
    let after_lock = client
        .get_lock_info(created_id.clone(), block)
        .await?
        .response
        .decode_lock_info()?;
    let after_token = client
        .get_token_info(id.clone(), block)
        .await?
        .response
        .token_state;
    ensure!(
        before_a == after_a
            && before_b == after_b
            && before_lock == after_lock
            && before_token.total_supply == after_token.total_supply
            && before_token.module_state == after_token.module_state,
        "Rejected transfer changed PLT state"
    );
    check(
        &mut client,
        block,
        a,
        b,
        &id,
        created_id.clone(),
        100,
        70,
        30,
        0,
    )
    .await?;

    let (block, receipt) = submit(
        &mut client,
        a,
        &[lock_ops::send_locked_tokens(
            id.clone(),
            created_id.clone(),
            a.address,
            b.address,
            amount(10),
            None,
        )],
        "lock-send",
    )
    .await?;
    let send_events = events(&receipt)?;
    ensure!(
        send_events.iter().any(|event| matches!(
            event.as_known(),
            Some(OperationEvent::Lock(LockEvent::UnlockAmount(e)))
                if e.lock_id == created_id
                    && e.token_id == id
                    && e.token_holder == (TokenHolder::Account { address: a.address })
                    && e.amount == amount(10)
        )),
        "Missing send unlock effect"
    );
    ensure!(
        send_events.iter().any(|event| {
            let Some(OperationEvent::Token(e)) = event.as_known() else {
                return false;
            };
            e.token_id == id
                && matches!(
                    &e.event,
                    TokenEventDetails::Transfer(t)
                        if t.from == (TokenHolder::Account { address: a.address })
                            && t.to == (TokenHolder::Account { address: b.address })
                            && t.amount == amount(10)
                )
        }),
        "Missing send transfer effect"
    );
    check(
        &mut client,
        block,
        a,
        b,
        &id,
        created_id.clone(),
        90,
        70,
        20,
        10,
    )
    .await?;

    let (block, receipt) = submit(
        &mut client,
        a,
        &[lock_ops::release_locked_tokens(
            id.clone(),
            created_id.clone(),
            a.address,
            amount(10),
            None,
        )],
        "lock-release",
    )
    .await?;
    ensure!(
        events(&receipt)?.iter().any(|event| matches!(
            event.as_known(),
            Some(OperationEvent::Lock(LockEvent::UnlockAmount(e)))
                if e.lock_id == created_id
                    && e.token_id == id
                    && e.token_holder == (TokenHolder::Account { address: a.address })
                    && e.amount == amount(10)
        )),
        "Missing release effect"
    );
    check(
        &mut client,
        block,
        a,
        b,
        &id,
        created_id.clone(),
        90,
        80,
        10,
        10,
    )
    .await?;

    let (block, receipt) = submit(
        &mut client,
        a,
        &[lock_ops::cancel_lock(created_id.clone(), 1, None)],
        "lock-cancel",
    )
    .await?;
    ensure!(
        events(&receipt)?.iter().any(|event| matches!(
            event.as_known(),
            Some(OperationEvent::Lock(LockEvent::Destroy(e))) if e.lock_id == created_id
        )),
        "Missing destruction effect"
    );
    account(
        &mut client,
        block,
        a,
        &id,
        Some(created_id.clone()),
        90,
        90,
        0,
    )
    .await?;
    account(
        &mut client,
        block,
        b,
        &id,
        Some(created_id.clone()),
        10,
        10,
        0,
    )
    .await?;
    list(&mut client, block, created_id.clone(), false).await?;
    match client.get_lock_info(created_id, block).await {
        Err(e) if e.is_not_found() => (),
        other => anyhow::bail!("Expected lock NotFound, got {other:?}"),
    }
    Ok(())
}

async fn submit(
    client: &mut Client,
    a: &GenesisAccount,
    ops: &[OperationInput],
    label: &str,
) -> Result<(BlockHash, BlockItemSummary)> {
    let nonce = client
        .get_next_account_sequence_number(&a.address)
        .await?
        .nonce;
    let tx = send::operations(&a.account_keys, a.address, nonce, operations::expiry(), ops);
    operations::submit_receipt(client, BlockItem::AccountTransaction(tx), label)
        .await
        .with_context(|| format!("{label} transaction failed"))
}

fn events(
    receipt: &BlockItemSummary,
) -> Result<&[concordium_rust_sdk::v2::Upward<OperationEvent>]> {
    let effects = receipt
        .details
        .as_known()
        .and_then(|d| d.as_account_transaction())
        .and_then(|t| t.effects.as_known())
        .context("Missing account effects")?;
    let AccountTransactionEffects::TokenUpdate { events } = effects else {
        anyhow::bail!("Expected successful token update: {receipt:?}")
    };
    Ok(events)
}

#[allow(clippy::too_many_arguments)]
async fn account(
    client: &mut Client,
    block: BlockHash,
    who: &GenesisAccount,
    id: &TokenId,
    lock: Option<LockId>,
    total: u64,
    available: u64,
    locked: u64,
) -> Result<()> {
    let info = client
        .get_account_info(&who.address.into(), block)
        .await?
        .response;
    let Some(token) = info.tokens.iter().find(|t| t.token_id == *id) else {
        ensure!(
            total == 0 && available == 0 && locked == 0,
            "Missing token balance"
        );
        return Ok(());
    };
    let state = token.state.decode_module_state()?;
    ensure!(
        token.state.balance == amount(total)
            && state.available.unwrap_or(token.state.balance) == amount(available),
        "Wrong account balance: {token:?}"
    );
    if let Some(lock) = lock {
        let matches: Vec<_> = state.locks.iter().filter(|l| l.lock == lock).collect();
        if locked == 0 {
            ensure!(matches.is_empty(), "Lock still present in account state");
        } else {
            ensure!(
                matches.len() == 1 && matches[0].amount == amount(locked),
                "Wrong locked account amount: {matches:?}"
            );
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn check(
    client: &mut Client,
    block: BlockHash,
    a: &GenesisAccount,
    b: &GenesisAccount,
    id: &TokenId,
    lock: LockId,
    total: u64,
    available: u64,
    locked: u64,
    b_total: u64,
) -> Result<()> {
    account(
        client,
        block,
        a,
        id,
        Some(lock.clone()),
        total,
        available,
        locked,
    )
    .await?;
    account(
        client,
        block,
        b,
        id,
        Some(lock.clone()),
        b_total,
        b_total,
        0,
    )
    .await?;
    let info = client
        .get_lock_info(lock.clone(), block)
        .await?
        .response
        .decode_lock_info()?;
    ensure!(info.lock == lock, "Wrong lock info ID");
    let funds: Vec<_> = info
        .funds
        .iter()
        .filter(|f| f.account == a.address.into())
        .flat_map(|f| f.amounts.iter())
        .filter(|v| v.token == *id)
        .collect();
    ensure!(
        funds.len() == 1 && funds[0].amount == amount(locked),
        "Wrong lock funds: {info:?}"
    );
    Ok(())
}

async fn list(client: &mut Client, block: BlockHash, lock: LockId, present: bool) -> Result<()> {
    let locks: Vec<_> = client
        .get_lock_list(block)
        .await?
        .response
        .try_collect()
        .await?;
    ensure!(
        locks.contains(&lock) == present,
        "Unexpected lock list membership"
    );
    Ok(())
}
