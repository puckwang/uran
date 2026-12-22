//! 連線上游時的 DNS 解析：解析結果是本機 (loopback、未指定位址)、link-local (含雲端 metadata
//! `169.254.169.254`、`fe80::/10`)、廣播或 metadata 服務 (`100.100.100.200`、`fd00:ec2::254`) 的位址一律剔除，
//! 全部被剔除時連線失敗 (fail closed)。區域網路的私有位址是使用者核准的上游，允許。
//!
//! uran 寫出設定時已拒絕這些「字面」位址 (`core/src/registry.rs` 的 `check_url`)；這裡擋的是解析到這些位址的
//! DNS 名稱 (例：`169.254.169.254.nip.io`、`localhost`)，在連線當下檢查，DNS 之後改變 (rebinding) 也擋得住。
//! 網址的 host 是 IP 字面時 reqwest 不經過這裡。

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use reqwest::dns::{Addrs, Name, Resolve, Resolving};

/// 不可連線的位址
pub fn forbidden(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => forbidden_v4(v4),
        IpAddr::V6(v6) => {
            // IPv4-mapped (`::ffff:a.b.c.d`) 與 IPv4-compatible (`::a.b.c.d`) 依 IPv4 判斷
            if let Some(v4) = v6.to_ipv4() {
                return forbidden_v4(v4) || v6.is_loopback() || v6.is_unspecified();
            }
            // 內嵌 IPv4 的轉換位址依 IPv4 判斷：NAT64 (`64:ff9b::/96`、`64:ff9b:1::/48`) 取最後 32 bit，
            // 6to4 (`2002::/16`) 取第 2、3 段
            let s = v6.segments();
            let embedded = if s[0] == 0x64 && s[1] == 0xff9b {
                Some(Ipv4Addr::from(((s[6] as u32) << 16) | s[7] as u32))
            } else if s[0] == 0x2002 {
                Some(Ipv4Addr::from(((s[1] as u32) << 16) | s[2] as u32))
            } else {
                None
            };
            if embedded.is_some_and(forbidden_v4) {
                return true;
            }
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (v6.segments()[0] & 0xffc0) == 0xfe80
                || v6 == Ipv6Addr::new(0xfd00, 0xec2, 0, 0, 0, 0, 0, 0x254)
        }
    }
}

fn forbidden_v4(ip: Ipv4Addr) -> bool {
    ip.is_loopback()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_multicast()
        || ip.octets()[0] == 0
        || ip == Ipv4Addr::new(100, 100, 100, 200)
}

/// 剔除 [`forbidden`] 的位址；沒有剩下時為錯誤
pub fn allowed(addrs: impl IntoIterator<Item = SocketAddr>) -> Result<Vec<SocketAddr>, &'static str> {
    let list: Vec<SocketAddr> = addrs.into_iter().filter(|a| !forbidden(a.ip())).collect();
    if list.is_empty() {
        return Err("the upstream host resolves only to forbidden addresses (local, link-local or metadata)");
    }
    Ok(list)
}

/// reqwest 的 DNS 解析 (系統解析器 + [`allowed`])
pub struct Guarded;

impl Resolve for Guarded {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_string();
        Box::pin(async move {
            let found = tokio::net::lookup_host((host.as_str(), 0)).await?;
            let list = allowed(found)?;
            Ok(Box::new(list.into_iter()) as Addrs)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_link_local_and_metadata_addresses_are_forbidden() {
        for bad in [
            "127.0.0.1",
            "127.1.2.3",
            "0.0.0.0",
            "0.1.2.3",
            "169.254.169.254",
            "169.254.0.1",
            "255.255.255.255",
            "224.0.0.1",
            "100.100.100.200",
            "::1",
            "::",
            "fe80::1",
            "febf::1",
            "ff02::1",
            "fd00:ec2::254",
            // 繞過：IPv4-mapped 與 IPv4-compatible 的 IPv6
            "::ffff:127.0.0.1",
            "::ffff:169.254.169.254",
            "::ffff:0.0.0.0",
            "::127.0.0.1",
            "::169.254.169.254",
            // 繞過：NAT64 與 6to4 內嵌的 IPv4
            "64:ff9b::a9fe:a9fe",
            "64:ff9b::127.0.0.1",
            "64:ff9b:1::a9fe:a9fe",
            "2002:a9fe:a9fe::",
            "2002:7f00:1::1",
            "2002:6464:64c8::",
        ] {
            assert!(forbidden(bad.parse().unwrap()), "{bad}");
        }
        for ok in [
            "10.0.0.5",
            "172.16.0.1",
            "192.168.1.2",
            "100.64.0.1",
            "8.8.8.8",
            "2001:db8::1",
            "fd00::1",
            "fec0::1",
            "::ffff:10.0.0.5",
            "64:ff9b::808:808",
            "2002:808:808::1",
        ] {
            assert!(!forbidden(ok.parse().unwrap()), "{ok}");
        }
    }

    #[test]
    fn only_allowed_addresses_are_kept() {
        let a = |s: &str| s.parse::<SocketAddr>().unwrap();
        assert_eq!(
            allowed([a("127.0.0.1:0"), a("10.0.0.5:0"), a("[::1]:0")]).unwrap(),
            [a("10.0.0.5:0")]
        );
        assert!(allowed([a("169.254.169.254:0"), a("[::ffff:127.0.0.1]:0")]).is_err());
        assert!(allowed([]).is_err());
    }

    /// 解析到 loopback 的名稱 (`localhost`) 連線失敗；名稱解析不到也是錯誤
    #[tokio::test]
    async fn names_resolving_to_local_addresses_fail() {
        let r = Guarded.resolve("localhost".parse().unwrap()).await;
        assert!(r.is_err());
        let r = Guarded.resolve("no-such-host.invalid".parse().unwrap()).await;
        assert!(r.is_err());
    }

    /// 上游 client：同一個服務以 IP 字面可以連線，以解析到 loopback 的名稱 (`localhost`) 連不上 (請求未送出)
    #[tokio::test]
    async fn upstream_client_refuses_names_of_local_addresses() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let served = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let s2 = served.clone();
        tokio::spawn(async move {
            while let Ok((mut c, _)) = listener.accept().await {
                s2.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let mut buf = [0u8; 1024];
                let _ = c.read(&mut buf).await;
                let _ = c
                    .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\nconnection: close\r\n\r\n")
                    .await;
            }
        });
        let client = crate::upstream::client(None, true).unwrap();
        let ok = client.get(format!("http://127.0.0.1:{port}/")).send().await.unwrap();
        assert_eq!(ok.status(), 200);
        for host in ["localhost", "LOCALHOST", "localhost."] {
            assert!(
                client.get(format!("http://{host}:{port}/")).send().await.is_err(),
                "{host}"
            );
        }
        assert_eq!(
            served.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "only the literal reached the server"
        );
    }
}
