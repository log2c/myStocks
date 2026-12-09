use gotdx::types::Market;

#[tokio::main]
async fn main() -> gotdx::Result<()> {
    let client = gotdx::Client::main().timeout_secs(6).build();

    let auction = client
        .stock_auction(Market::SZ.as_u8(), "000001", 0, 10)
        .await?;
    println!("auction items={}", auction.len());

    let top = client.stock_top_board(6, 10).await?;
    println!(
        "top board size={} increase={} decrease={} turnover={}",
        top.size,
        top.increase.len(),
        top.decrease.len(),
        top.turnover.len()
    );

    let unusual = client.stock_unusual(Market::SZ.as_u8(), 0, 10).await?;
    println!("unusual items={}", unusual.len());

    let orders = client
        .stock_history_orders(20261208, Market::SZ.as_u8(), "000001")
        .await?;
    println!(
        "history orders levels={} pre_close={:.2}",
        orders.list.len(),
        orders.pre_close
    );

    let encrypted = client
        .stock_quotes_encrypt(&[Market::SZ.as_u8()], &["000001"])
        .await?;
    println!("encrypted quotes items={}", encrypted.len());

    client.disconnect().await?;
    Ok(())
}
