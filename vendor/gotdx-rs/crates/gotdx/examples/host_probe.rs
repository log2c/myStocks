use std::time::Duration;

#[tokio::main]
async fn main() -> gotdx::Result<()> {
    let results = gotdx::probe_hosts(&gotdx::main_hosts(), Duration::from_secs(1)).await;
    let mut reachable: Vec<_> = results.into_iter().filter(|item| item.reachable).collect();
    reachable.sort_by_key(|item| item.latency);
    for item in reachable.iter().take(5) {
        println!("{} {} latency={:?}", item.name, item.address, item.latency);
    }
    Ok(())
}
