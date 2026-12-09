#[tokio::main]
async fn main() -> gotdx::Result<()> {
    let client = gotdx::Client::main().timeout_secs(10).build();

    let meta = client.get_file_meta("block.dat").await?;
    println!("block.dat size={}", meta.size);

    let items = client.stock_block("block.dat").await?;
    println!("block items={} first={:?}", items.len(), items.first());

    let info = client.get_server_info().await?;
    println!(
        "server delay={} sign={} time={}",
        info.delay, info.server_sign, info.time_now
    );

    let features = client.stock_feature452(0, 10).await?;
    println!("feature452 items={}", features.len());

    let trans = client
        .stock_history_transaction_with_trans(20261208, 0, "000001", 0, 10)
        .await?;
    println!(
        "with-trans items={} pre_close={:.2}",
        trans.list.len(),
        trans.pre_close
    );

    client.disconnect().await?;
    Ok(())
}
