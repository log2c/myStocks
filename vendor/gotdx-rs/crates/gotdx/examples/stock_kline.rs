use gotdx::types::{KLineType, Market};

#[tokio::main]
async fn main() -> gotdx::Result<()> {
    let client = gotdx::Client::main().timeout_secs(6).build();
    let bars = client
        .stock_kline(
            KLineType::DAILY.as_u16(),
            Market::SZ.as_u8(),
            "000001",
            0,
            10,
            1,
            0,
        )
        .await?;
    for bar in bars {
        println!(
            "{} open={:.2} close={:.2} high={:.2} low={:.2} vol={:.0}",
            bar.date_time, bar.open, bar.close, bar.high, bar.low, bar.vol
        );
    }
    client.disconnect().await?;
    Ok(())
}
