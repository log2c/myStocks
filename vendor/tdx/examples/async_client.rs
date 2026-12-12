//! Minimal dependency-consumer example. Supply a standard server address as argv[1].

use std::env;

use chrono::DateTime;
use tdx::{client::standard::Client, Exchange};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let address = env::args()
        .nth(1)
        .unwrap_or_else(|| "127.0.0.1:7709".to_owned());
    let client = Client::connect(address).await?;
    client.setup().await?;
    let as_of = DateTime::parse_from_rfc3339("2026-01-01T00:00:00+08:00")?;
    let quotes = client
        .get_quotes(vec!["sh600000".to_owned()], as_of)
        .await?;
    println!("{} quote(s)", quotes.len());
    let count = client.get_count(Exchange::SH).await?;
    println!("Shanghai security count: {}", count.count);
    client.close().await?;
    Ok(())
}
