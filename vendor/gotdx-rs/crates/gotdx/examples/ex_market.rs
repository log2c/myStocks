use gotdx::types::constants::ExCategoryUSStock;

#[tokio::main]
async fn main() -> gotdx::Result<()> {
    let client = gotdx::Client::ex().timeout_secs(8).build();

    let count = client.ex_count().await?;
    println!("ex count={count}");

    let categories = client.ex_category_list().await?;
    println!("ex categories={}", categories.len());

    let quotes = client.ex_quotes(&[ExCategoryUSStock], &["TSLA"]).await?;
    println!("ex quotes={}", quotes.len());
    if let Some(quote) = quotes.first() {
        println!("TSLA price={:.2}", quote.close);
    }

    let klines = client
        .ex_kline(ExCategoryUSStock, "TSLA", 4, 0, 5, 1)
        .await?;
    println!("ex klines={}", klines.len());

    client.disconnect().await?;
    Ok(())
}
