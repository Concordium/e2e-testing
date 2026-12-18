use super::super::super::TestContext;
use super::fund_send_release_cancel::{account, amount, check, events};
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
            TokenModuleInitializationParameters, operations as lock_ops, token_operations,
        },
        updates::CreatePlt,
    },
    protocol_level_tokens::{LockEvent, OperationEvent, TokenEventDetails},
    types::{
        AccountTransactionEffects, BlockItemSummary, RejectReason,
        hashes::BlockHash,
        transactions::{BlockItem, send},
    },
    v2::Client,
};

pub(super) struct FundedLock<'a> {
    pub token: TokenId,
    pub id: LockId,
    pub funder: &'a GenesisAccount,
    pub operator: &'a GenesisAccount,
    pub recipient: &'a GenesisAccount,
}

impl<'a> FundedLock<'a> {
    pub async fn create(
        client: &mut Client,
        context: &TestContext,
        token: TokenId,
        funder: &'a GenesisAccount,
        operator: &'a GenesisAccount,
        recipient: &'a GenesisAccount,
    ) -> Result<(BlockHash, Self)> {
        let params = TokenModuleInitializationParameters {
            name: Some("Lock payout".into()),
            metadata: Some(MetadataUrl {
                url: "https://example.invalid/lock-payout".into(),
                checksum_sha_256: None,
                additional: Default::default(),
            }),
            governance_account: Some(funder.address.into()),
            mintable: Some(true),
            burnable: Some(false),
            allow_list: Some(false),
            deny_list: Some(false),
            initial_supply: None,
        };
        let (_, receipt) = {
            let keys = context.governance.lock().await;
            operations::create_token(
                client,
                &keys,
                CreatePlt {
                    token_id: token.clone(),
                    token_module: operations::TOKEN_MODULE.parse()?,
                    decimals: 0,
                    initialization_parameters: cbor_encode(&params).into(),
                },
            )
            .await
            .context("Create lock payout token")?
        };
        ensure!(
            receipt.is_success().as_known() == Some(&true),
            "Token creation failed: {receipt:?}"
        );
        let (minted_at, receipt) = operations::update_token(
            client,
            funder,
            &token,
            [token_operations::mint_tokens(amount(100))]
                .into_iter()
                .collect(),
            "lock-payout-mint",
        )
        .await?;
        ensure!(
            receipt.is_success().as_known() == Some(&true),
            "Mint failed: {receipt:?}"
        );

        let index = client
            .get_account_info(&funder.address.into(), minted_at)
            .await?
            .response
            .account_index;
        let nonce = client
            .get_next_account_sequence_number(&funder.address)
            .await?
            .nonce;
        let id = LockId::new(index, nonce, 0);
        let config = LockCreateConfig::SimpleV0(SimpleLockConfigV0 {
            recipients: LockRecipients::Limited(vec![recipient.address.into()]),
            holders: vec![funder.address.into()],
            expiry: TransactionTime::hours_after(1),
            roles: vec![
                SimpleLockConfigRoles {
                    account: funder.address.into(),
                    roles: vec![SimpleLockConfigCapability::Cancel],
                },
                SimpleLockConfigRoles {
                    account: operator.address.into(),
                    roles: vec![SimpleLockConfigCapability::Send],
                },
            ],
            tokens: vec![token.clone()],
            metadata: None,
        });
        let tx = send::operations(
            &funder.account_keys,
            funder.address,
            nonce,
            operations::expiry(),
            &[
                lock_ops::create_lock(config),
                lock_ops::fund_lock(token.clone(), id.clone(), amount(30), None),
            ],
        );
        let (block, receipt) = operations::submit_receipt(
            client,
            BlockItem::AccountTransaction(tx),
            "lock-payout-create-fund",
        )
        .await?;
        events(&receipt)?;
        let lock = Self {
            token,
            id,
            funder,
            operator,
            recipient,
        };
        lock.check_balances(client, block, 0).await?;
        Ok((block, lock))
    }

    pub fn payout_to(&self, recipient: &GenesisAccount) -> OperationInput {
        lock_ops::send_locked_tokens(
            self.token.clone(),
            self.id.clone(),
            self.funder.address,
            recipient.address,
            amount(10),
            None,
        )
    }

    pub async fn check_balances(
        &self,
        client: &mut Client,
        block: BlockHash,
        paid: u64,
    ) -> Result<()> {
        check(
            client,
            block,
            self.funder,
            self.recipient,
            &self.token,
            self.id.clone(),
            100 - paid,
            70,
            30 - paid,
            paid,
        )
        .await?;
        account(
            client,
            block,
            self.operator,
            &self.token,
            Some(self.id.clone()),
            0,
            0,
            0,
        )
        .await
    }

    pub fn check_payout(&self, receipt: &BlockItemSummary) -> Result<()> {
        check_send_effects(
            receipt,
            &self.token,
            &self.id,
            self.funder,
            self.recipient,
            amount(10),
        )
    }
}

pub(super) fn rejection(receipt: &BlockItemSummary) -> Result<&RejectReason> {
    let effects = receipt
        .details
        .as_known()
        .and_then(|details| details.as_account_transaction())
        .and_then(|tx| tx.effects.as_known());
    let Some(AccountTransactionEffects::None { reject_reason, .. }) = effects else {
        anyhow::bail!("Expected rejected account transaction: {receipt:?}");
    };
    reject_reason
        .as_known()
        .with_context(|| format!("Unknown rejection: {receipt:?}"))
}

pub(super) fn check_send_effects(
    receipt: &BlockItemSummary,
    token: &TokenId,
    lock: &LockId,
    source: &GenesisAccount,
    recipient: &GenesisAccount,
    sent: TokenAmount,
) -> Result<()> {
    let send_events = events(receipt)?;
    ensure!(
        send_events.iter().any(|event| matches!(
            event.as_known(),
            Some(OperationEvent::Lock(LockEvent::UnlockAmount(e)))
                if &e.lock_id == lock && &e.token_id == token
                    && e.token_holder == (TokenHolder::Account { address: source.address })
                    && e.amount == sent
        )),
        "Missing send unlock effect: {receipt:?}"
    );
    ensure!(
        send_events.iter().any(|event| {
            let Some(OperationEvent::Token(e)) = event.as_known() else {
                return false;
            };
            &e.token_id == token
                && matches!(
                    &e.event,
                    TokenEventDetails::Transfer(t)
                        if t.from == (TokenHolder::Account { address: source.address })
                            && t.to == (TokenHolder::Account { address: recipient.address })
                            && t.amount == sent
                )
        }),
        "Missing send transfer effect: {receipt:?}"
    );
    Ok(())
}
