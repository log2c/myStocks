use gotdx::types::Market;

#[tokio::main]
async fn main() -> gotdx::Result<()> {
    let client = gotdx::Client::main().timeout_secs(6).build();
    for market in [Market::SZ, Market::SH, Market::BJ] {
        let count = client.stock_count(market.as_u8()).await?;
        println!("market={} count={}", market, count);
    }
    client.disconnect().await?;
    Ok(())
}
