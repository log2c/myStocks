#[tokio::main]
async fn main() -> gotdx::Result<()> {
    let client = gotdx::IcfqsClient::new().with_timeout(std::time::Duration::from_secs(10));
    let raw = client.topic_list_raw("", "", 1).await?;
    let tables = client.format_tables(&raw);
    println!(
        "icfqs tables={} first_rows={}",
        tables.len(),
        tables.first().map(|t| t.rows.len()).unwrap_or(0)
    );
    Ok(())
}
