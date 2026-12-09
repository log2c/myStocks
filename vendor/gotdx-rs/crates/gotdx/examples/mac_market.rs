use gotdx::types::constants::BoardTypeAll;

#[tokio::main]
async fn main() -> gotdx::Result<()> {
    let client = gotdx::Client::mac().timeout_secs(8).build();

    let count = client.mac_board_count(BoardTypeAll).await?;
    println!("mac board count={count}");

    let boards = client.mac_board_list(BoardTypeAll, 10).await?;
    println!("mac boards={}", boards.len());
    if let Some(board) = boards.first() {
        println!("board {} {}", board.code, board.name);
    }

    let quotes = client.mac_quotes(0, "000001").await?;
    println!(
        "mac quote code={} price={:.2} charts={}",
        quotes.code,
        quotes.price,
        quotes.chart_data.len()
    );

    client.disconnect().await?;
    Ok(())
}
