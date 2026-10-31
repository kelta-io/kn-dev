//! `upstreams --http 127.0.0.1:0 --raw 127.0.0.1:0 --id a` — prints the bound addresses as one
//! JSON line on stdout, then serves until killed.

use tokio::net::TcpListener;

#[tokio::main(flavor = "multi_thread", worker_threads = 4)]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mut http = "127.0.0.1:0".to_string();
    let mut raw = "127.0.0.1:0".to_string();
    let mut id = "up".to_string();
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--http" => http = args[i + 1].clone(),
            "--raw" => raw = args[i + 1].clone(),
            "--id" => id = args[i + 1].clone(),
            other => panic!("unknown arg {other}"),
        }
        i += 2;
    }
    let hl = TcpListener::bind(&http).await.expect("bind http");
    let rl = TcpListener::bind(&raw).await.expect("bind raw");
    println!(
        "{}",
        serde_json::json!({
            "http": hl.local_addr().expect("addr").to_string(),
            "raw": rl.local_addr().expect("addr").to_string(),
        })
    );
    tokio::spawn(upstreams::serve_raw(rl));
    upstreams::serve_http(hl, &id).await;
}
