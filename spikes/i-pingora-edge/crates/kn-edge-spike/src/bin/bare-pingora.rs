//! Baseline: the smallest Pingora proxy (no filters). `BARE_LISTEN=.. BARE_UP=.. bare-pingora -c conf.yaml`

use async_trait::async_trait;
use pingora::prelude::*;

struct Bare {
    up: std::net::SocketAddr,
}

#[async_trait]
impl ProxyHttp for Bare {
    type CTX = ();
    fn new_ctx(&self) {}
    async fn upstream_peer(&self, _s: &mut Session, _c: &mut ()) -> Result<Box<HttpPeer>> {
        Ok(Box::new(HttpPeer::new(self.up, false, String::new())))
    }
}

fn main() {
    let listen = std::env::var("BARE_LISTEN").expect("BARE_LISTEN");
    let up = std::env::var("BARE_UP").expect("BARE_UP").parse().expect("BARE_UP addr");
    let mut server = Server::new(Some(Opt::parse_args())).expect("server");
    server.bootstrap();
    let mut svc = http_proxy_service(&server.configuration, Bare { up });
    svc.add_tcp(&listen);
    server.add_service(svc);
    server.run_forever();
}
