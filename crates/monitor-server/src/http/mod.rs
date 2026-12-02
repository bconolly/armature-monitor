pub mod bootstrap;
pub mod guard;
pub mod headers;
pub mod ws;

use std::io;
use std::net::Ipv4Addr;

use tokio::net::TcpListener;

/// Listens on 127.0.0.1 only; port 0 picks a free one. Never a wildcard address,
/// so other machines cannot reach the server.
pub async fn bind_loopback(port: u16) -> io::Result<TcpListener> {
    TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn server_binds_loopback_only() {
        let l = bind_loopback(0).await.unwrap();
        let addr = l.local_addr().unwrap();
        assert_eq!(addr.ip(), std::net::IpAddr::V4(Ipv4Addr::LOCALHOST));
        assert!(!addr.ip().is_unspecified());
    }
}
