use std::time::Duration;

fn main() -> gotdx::Result<()> {
    let client = gotdx::blocking::Client::main()
        .timeout(Duration::from_secs(6))
        .build()?;
    let count = client.stock_count(0)?;
    println!("market=SZ count={count}");
    client.disconnect()?;
    Ok(())
}
