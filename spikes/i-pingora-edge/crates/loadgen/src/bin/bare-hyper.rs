//! Baseline for the fallback: a plain hyper reverse proxy (hyper-util legacy pooled client,
//! auto h1/h2c server). No filters. `bare-hyper <listen> <upstream> [threads]`

use std::net::SocketAddr;

use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::client::legacy::Client;
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder;
use tokio::net::TcpListener;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let listen: SocketAddr = a[1].parse().expect("listen");
    let up: SocketAddr = a[2].parse().expect("upstream");
    let threads: usize = a.get(3).and_then(|t| t.parse().ok()).unwrap_or(4);
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(threads)
        .enable_all()
        .build()
        .expect("rt");
    rt.block_on(async move {
        let client: Client<_, Incoming> = Client::builder(TokioExecutor::new()).build_http();
        let l = TcpListener::bind(listen).await.expect("bind");
        loop {
            let Ok((s, _)) = l.accept().await else { continue };
            let _ = s.set_nodelay(true);
            let client = client.clone();
            tokio::spawn(async move {
                let svc = service_fn(move |mut req: hyper::Request<Incoming>| {
                    let client = client.clone();
                    async move {
                        let pq = req.uri().path_and_query().map(|p| p.as_str().to_string()).unwrap_or_default();
                        *req.uri_mut() = format!("http://{up}{pq}").parse().expect("uri");
                        client.request(req).await
                    }
                });
                let _ = Builder::new(TokioExecutor::new())
                    .serve_connection_with_upgrades(TokioIo::new(s), svc)
                    .await;
            });
        }
    });
}
