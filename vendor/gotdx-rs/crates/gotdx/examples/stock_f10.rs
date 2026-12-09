use gotdx::types::Market;

#[tokio::main]
async fn main() -> gotdx::Result<()> {
    let client = gotdx::Client::main().timeout_secs(10).build();
    let bundle = client.stock_f10(Market::SZ.as_u8(), "000001").await?;
    println!(
        "f10 sections={} xdxr={} finance={}",
        bundle.sections.len(),
        bundle.xdxr.len(),
        bundle.finance.is_some()
    );
    if let Some(section) = bundle.sections.first() {
        println!("first section: {}", section.name);
        println!("{}", section.content.lines().next().unwrap_or(""));
    }
    client.disconnect().await?;
    Ok(())
}
