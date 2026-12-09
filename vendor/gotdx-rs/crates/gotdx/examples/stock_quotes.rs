use gotdx::types::Market;

#[tokio::main]
async fn main() -> gotdx::Result<()> {
    let client = gotdx::Client::main().timeout_secs(6).build();
    let quotes = client
        .stock_quotes_detail(
            &[Market::SZ.as_u8(), Market::SH.as_u8()],
            &["000001", "600519"],
        )
        .await?;
    for quote in quotes {
        println!(
            "{} {} price={:.2} pre_close={:.2} turnover={:.2}%",
            quote.market, quote.code, quote.price, quote.pre_close, quote.turnover
        );
    }
    client.disconnect().await?;
    Ok(())
}
