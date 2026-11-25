use super::super::TestContext;
use anyhow::{Context, ensure};
use std::time::Duration;

pub(super) fn register(registry: &mut crate::registry::TestRegistry<super::SmokeTest>) {
    registry
        .group("Health")
        .register(
            "Node is reachable",
            super::SmokeTest {
                required_accounts: 0,
                run: Box::new(|fixtures, _accounts| Box::pin(node_is_reachable(fixtures))),
            },
        )
        .register(
            "Node produces blocks",
            super::SmokeTest {
                required_accounts: 0,
                run: Box::new(|fixtures, _accounts| Box::pin(node_produces_blocks(fixtures))),
            },
        );
}

const TIMEOUT: Duration = Duration::from_secs(30);

async fn node_is_reachable(fixtures: &TestContext) -> anyhow::Result<()> {
    let mut client = fixtures.validator_node.connect().await?;
    tokio::time::timeout(TIMEOUT, client.get_node_info())
        .await
        .context("health::node_is_reachable timed out after 30 seconds")??;
    Ok(())
}

async fn node_produces_blocks(fixtures: &TestContext) -> anyhow::Result<()> {
    let mut client = fixtures.validator_node.connect().await?;
    let info = tokio::time::timeout(TIMEOUT, client.get_consensus_info())
        .await
        .context("health::node_produces_blocks timed out after 30 seconds")??;
    ensure!(
        info.best_block_height.height >= 1,
        "expected best block height >= 1, got {}",
        info.best_block_height.height
    );
    Ok(())
}
