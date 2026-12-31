//! 啟動真的 `uplink` 與 `outlet`，以假的 core 在中間轉 frame

use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream, UnixStream};
use umbriel::mux::{CHUNK, WINDOW};
use umbriel::{CONTROL_SOCKET, outbound};

const PING: [u8; 9] = [6, 0, 0, 0, 0, 0, 0, 0, 0];

struct Rig {
    uplink: PathBuf,
    outlet: PathBuf,
    /// worker 的 egress 連的位址
    proxy: SocketAddr,
    egress: TcpListener,
    _tmp: tempfile::TempDir,
}

async fn control(dir: &std::path::Path) -> UnixStream {
    for _ in 0..200 {
        if let Ok(s) = UnixStream::connect(dir.join(CONTROL_SOCKET)).await {
            return s;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("no control socket");
}

async fn rig() -> Rig {
    let tmp = tempfile::tempdir().unwrap();
    let (uplink, outlet) = (tmp.path().join("up"), tmp.path().join("out"));
    let free = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy = free.local_addr().unwrap();
    drop(free);
    let egress = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let to = egress.local_addr().unwrap().to_string();
    let (a, b) = (uplink.clone(), outlet.clone());
    tokio::spawn(async move { outbound::uplink(&a, proxy, std::future::pending()).await.unwrap() });
    tokio::spawn(async move { outbound::outlet(&b, to, std::future::pending()).await.unwrap() });
    control(&uplink).await;
    control(&outlet).await;
    Rig {
        uplink,
        outlet,
        proxy,
        egress,
        _tmp: tmp,
    }
}

async fn frame(r: &mut (impl AsyncRead + Unpin)) -> Option<(u8, u32, Vec<u8>)> {
    let mut h = [0u8; 9];
    r.read_exact(&mut h).await.ok()?;
    let mut body = vec![0; u32::from_be_bytes(h[5..9].try_into().unwrap()) as usize];
    r.read_exact(&mut body).await.ok()?;
    Some((h[0], u32::from_be_bytes(h[1..5].try_into().unwrap()), body))
}

fn bytes(kind: u8, id: u32, body: &[u8]) -> Vec<u8> {
    let mut f = vec![kind];
    f.extend(id.to_be_bytes());
    f.extend((body.len() as u32).to_be_bytes());
    f.extend(body);
    f
}

/// uplink 的編號是雙數，outlet 收單數
async fn copy(mut r: OwnedReadHalf, mut w: OwnedWriteHalf, up: bool) {
    while let Some((kind, id, body)) = frame(&mut r).await {
        let id = if up { id + 1 } else { id - 1 };
        let body = match kind {
            7 => {
                assert_eq!(body, b"egress");
                b"guest:3".to_vec()
            }
            _ => body,
        };
        if w.write_all(&bytes(kind, id, &body)).await.is_err() {
            return;
        }
    }
}

impl Rig {
    async fn bridge(&self) -> tokio::task::JoinHandle<()> {
        let (mut a, mut b) = (control(&self.uplink).await, control(&self.outlet).await);
        a.write_all(&PING).await.unwrap();
        b.write_all(&PING).await.unwrap();
        let ((ar, aw), (br, bw)) = (a.into_split(), b.into_split());
        let h = tokio::spawn(async move {
            tokio::select! { () = copy(ar, bw, true) => {} () = copy(br, aw, false) => {} }
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        h
    }

    /// egress-hosts 收到的一條：先是代表 worker 的一行
    async fn accepted(&self) -> TcpStream {
        let (mut s, _) = self.egress.accept().await.unwrap();
        let mut line = Vec::new();
        while !line.ends_with(b"\r\n") {
            line.push(s.read_u8().await.unwrap());
        }
        assert_eq!(line, b"PROXY TCP4 10.231.2.13 10.231.2.1 1 5140\r\n");
        s
    }
}

async fn closed(s: &mut TcpStream) -> bool {
    let mut b = [0u8; 1];
    matches!(
        tokio::time::timeout(Duration::from_secs(5), s.read(&mut b)).await,
        Ok(Ok(0) | Err(_))
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn data_arrives_unchanged_and_ends_on_both_sides() {
    let rig = rig().await;
    let _bridge = rig.bridge().await;
    let mut client = TcpStream::connect(rig.proxy).await.unwrap();
    let mut server = rig.accepted().await;
    // 超過一個額度，才會用到 CREDIT
    let data: Vec<u8> = (0..WINDOW * 3 + 7).map(|i| (i % 251) as u8).collect();
    let want = data.clone();
    let send = tokio::spawn(async move {
        client.write_all(&data).await.unwrap();
        client.shutdown().await.unwrap();
        let mut back = Vec::new();
        client.read_to_end(&mut back).await.unwrap();
        back
    });
    let mut got = Vec::new();
    server.read_to_end(&mut got).await.unwrap();
    assert!(got == want);
    server.write_all(&got).await.unwrap();
    drop(server);
    assert!(send.await.unwrap() == want);
}

/// 沒有讀的一條不擋住其他的
#[tokio::test(flavor = "multi_thread")]
async fn a_stuck_connection_does_not_block_others() {
    let rig = rig().await;
    let _bridge = rig.bridge().await;
    let mut stuck = TcpStream::connect(rig.proxy).await.unwrap();
    let _unread = rig.accepted().await;
    let flood = tokio::spawn(async move { while stuck.write_all(&[0; CHUNK]).await.is_ok() {} });
    tokio::time::sleep(Duration::from_millis(300)).await;
    let mut client = TcpStream::connect(rig.proxy).await.unwrap();
    let mut server = rig.accepted().await;
    client.write_all(b"hi").await.unwrap();
    let mut b = [0u8; 2];
    server.read_exact(&mut b).await.unwrap();
    assert_eq!(&b, b"hi");
    flood.abort();
}

/// manager 沒有接上時立刻關閉；接上又斷掉時，進行中的也結束，之後可以再接上
#[tokio::test(flavor = "multi_thread")]
async fn without_a_manager_nothing_gets_out() {
    let rig = rig().await;
    assert!(closed(&mut TcpStream::connect(rig.proxy).await.unwrap()).await);
    let bridge = rig.bridge().await;
    let mut client = TcpStream::connect(rig.proxy).await.unwrap();
    let mut server = rig.accepted().await;
    bridge.abort();
    assert!(closed(&mut client).await && closed(&mut server).await);
    assert!(closed(&mut TcpStream::connect(rig.proxy).await.unwrap()).await);
    let _again = rig.bridge().await;
    let _client = TcpStream::connect(rig.proxy).await.unwrap();
    rig.accepted().await;
}

/// 不是 uran 會送的 frame：整條通道中斷；不認得的目的地只拒絕那一條
#[tokio::test(flavor = "multi_thread")]
async fn unexpected_frames_are_refused() {
    let rig = rig().await;
    for bad in [
        bytes(9, 1, b""),
        bytes(1, 1, &[0, 80]),
        bytes(7, 2, b"guest:1"),
        bytes(7, 1, &[b'x'; 65]),
        bytes(6, 0, b"x"),
        vec![2, 0, 0, 0, 1, 0xff, 0xff, 0xff, 0xff],
    ] {
        let mut c = control(&rig.outlet).await;
        c.write_all(&PING).await.unwrap();
        c.write_all(&bad).await.unwrap();
        let mut rest = Vec::new();
        let end = tokio::time::timeout(Duration::from_secs(5), c.read_to_end(&mut rest)).await;
        assert!(end.is_ok() && rest.is_empty(), "{bad:?}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let mut c = control(&rig.outlet).await;
    c.write_all(&PING).await.unwrap();
    for (id, dest) in [
        (1, "guest:200"),
        (3, "127.0.0.1:22"),
        (5, "guest:1\r\nPROXY"),
        (7, "egress"),
    ] {
        c.write_all(&bytes(7, id, dest.as_bytes())).await.unwrap();
        assert_eq!(frame(&mut c).await.unwrap(), (4, id, Vec::new()), "{dest}");
    }
    // uplink 不替 manager 開任何連線
    let mut c = control(&rig.uplink).await;
    c.write_all(&PING).await.unwrap();
    c.write_all(&bytes(7, 1, b"guest:1")).await.unwrap();
    assert_eq!(frame(&mut c).await.unwrap(), (4, 1, Vec::new()));
}

/// healthcheck 只連線：不佔用通道；第二條通道不會取代第一條
#[tokio::test(flavor = "multi_thread")]
async fn only_one_core_at_a_time() {
    let rig = rig().await;
    let _health = control(&rig.uplink).await;
    let _bridge = rig.bridge().await;
    let mut second = control(&rig.uplink).await;
    second.write_all(&PING).await.unwrap();
    let mut b = [0u8; 1];
    let end = tokio::time::timeout(Duration::from_secs(5), second.read(&mut b)).await;
    assert!(matches!(end, Ok(Ok(0) | Err(_))));
    let _client = TcpStream::connect(rig.proxy).await.unwrap();
    rig.accepted().await;
}
