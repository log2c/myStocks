use gotdx::types::Market;

#[tokio::main]
async fn main() -> gotdx::Result<()> {
    let client = gotdx::Client::main().timeout_secs(6).build();
    let items = client
        .stock_history_transaction(20261208, Market::SZ.as_u8(), "000001", 0, 20)
        .await?;
    for item in &items {
        println!(
            "{} price={:.2} vol={} action={}",
            item.time, item.price, item.vol, item.action
        );
    }
    println!("total={}", items.len());
    client.disconnect().await?;
    Ok(())
}
