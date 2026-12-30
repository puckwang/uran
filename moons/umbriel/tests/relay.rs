//! 啟動真的 `relay::run`，以假的 core、主庫與備庫測試

use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream, UnixStream};
use umbriel::relay::{self, Ports};
use umbriel::{CONTROL_SOCKET, UPSTREAM_SOCKET};

struct Rig {
    dir: PathBuf,
    agents: SocketAddr,
    replica: SocketAddr,
    _tmp: tempfile::TempDir,
}

struct Core {
    lines: Lines<BufReader<OwnedReadHalf>>,
    w: OwnedWriteHalf,
}

impl Core {
    async fn send(&mut self, v: Value) {
        self.w.write_all(format!("{v}\n").as_bytes()).await.unwrap();
    }

    async fn opened(&mut self) -> u64 {
        let line = self.lines.next_line().await.unwrap().unwrap();
        let v: Value = serde_json::from_str(&line).unwrap();
        v["open"]["id"].as_u64().unwrap()
    }
}

async fn free() -> SocketAddr {
    TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap()
}

/// 收到什麼就回 `<名稱>:<內容>`
async fn echo<S: AsyncReadExt + AsyncWriteExt + Unpin>(mut s: S, name: &str) {
    let mut buf = [0u8; 64];
    while let Ok(n @ 1..) = s.read(&mut buf).await {
        let mut out = name.as_bytes().to_vec();
        out.push(b':');
        out.extend(&buf[..n]);
        if s.write_all(&out).await.is_err() {
            return;
        }
    }
}

impl Rig {
    async fn start() -> Rig {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("u");
        let (agents, replica) = (free().await, free().await);
        let db = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let ports = Ports {
            agents: Some(agents),
            replica,
            local: db.local_addr().unwrap(),
        };
        tokio::spawn(async move {
            while let Ok((s, _)) = db.accept().await {
                tokio::spawn(echo(s, "standby"));
            }
        });
        let at = dir.clone();
        tokio::spawn(async move { relay::run(&at, ports, std::future::pending()).await.unwrap() });
        for _ in 0..200 {
            if TcpStream::connect(replica).await.is_ok() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        Rig {
            dir,
            agents,
            replica,
            _tmp: tmp,
        }
    }

    async fn core(&self, first: Value) -> Core {
        let (r, w) = UnixStream::connect(self.dir.join(CONTROL_SOCKET))
            .await
            .unwrap()
            .into_split();
        let mut c = Core {
            lines: BufReader::new(r).lines(),
            w,
        };
        c.send(first).await;
        c
    }

    async fn attach(&self, id: u64) -> UnixStream {
        let mut s = UnixStream::connect(self.dir.join(UPSTREAM_SOCKET)).await.unwrap();
        s.write_all(&id.to_be_bytes()).await.unwrap();
        s
    }

    async fn agent(&self) -> TcpStream {
        for _ in 0..200 {
            if let Ok(s) = TcpStream::connect(self.agents).await {
                return s;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("not listening");
    }
}

/// 送一次並讀回答；連線被關閉時為空字串
async fn ask(s: &mut TcpStream, q: &str) -> String {
    let _ = s.write_all(q.as_bytes()).await;
    let mut buf = [0u8; 64];
    let n = tokio::time::timeout(Duration::from_secs(5), s.read(&mut buf))
        .await
        .expect("no answer")
        .unwrap_or(0);
    String::from_utf8_lossy(&buf[..n]).into_owned()
}

#[tokio::test]
async fn agents_follow_the_mode_and_replication_always_goes_to_the_primary() {
    let rig = Rig::start().await;
    assert!(
        TcpStream::connect(rig.agents).await.is_err(),
        "nothing before core says so"
    );
    let mut core = rig.core(json!({"mode": "upstream"})).await;

    let mut a = rig.agent().await;
    let id = core.opened().await;
    tokio::spawn(echo(rig.attach(id).await, "primary"));
    assert_eq!(ask(&mut a, "x").await, "primary:x");

    // 斷線：現有的連線中斷，新的接到這台的備庫，不再向 core 要
    core.send(json!({"mode": "local"})).await;
    assert_eq!(ask(&mut a, "y").await, "");
    let mut b = rig.agent().await;
    assert_eq!(ask(&mut b, "z").await, "standby:z");

    // 複製仍然找主庫；core 說接不上時立刻關閉，不會改接這台
    let mut r = TcpStream::connect(rig.replica).await.unwrap();
    let id = core.opened().await;
    core.send(json!({"failed": id})).await;
    assert_eq!(ask(&mut r, "r").await, "");
    // 晚到的 attach 沒有人在等
    let mut late = rig.attach(id).await;
    assert_eq!(late.read(&mut [0u8; 1]).await.unwrap_or(0), 0);

    // 連上：讀備庫的連線中斷，才會重新連到主庫
    core.send(json!({"mode": "upstream"})).await;
    assert_eq!(ask(&mut b, "z").await, "");
    let mut c = rig.agent().await;
    let id = core.opened().await;
    tokio::spawn(echo(rig.attach(id).await, "primary"));
    assert_eq!(ask(&mut c, "w").await, "primary:w");

    // core 停了：這台的內容可能即將換掉，不接
    drop(core);
    assert_eq!(ask(&mut c, "w").await, "");
    let mut d = rig.agent().await;
    assert_eq!(ask(&mut d, "v").await, "");
}

/// core 重新連上之後，上一條通道的結束不會蓋掉新指定的接向
#[tokio::test(flavor = "multi_thread")]
async fn an_ended_channel_does_not_override_the_next_one() {
    let rig = Rig::start().await;
    drop(rig.core(json!({"mode": "local"})).await);
    for n in 0..200 {
        // 上一條還沒結束時新的會被拒絕：再試
        let core = loop {
            let mut c = rig.core(json!({"mode": "local"})).await;
            match tokio::time::timeout(Duration::from_millis(20), c.lines.next_line()).await {
                Err(_) => break c,
                Ok(_) => continue,
            }
        };
        let mut a = rig.agent().await;
        assert_eq!(ask(&mut a, "1").await, "standby:1", "round {n}");
        drop(core);
    }
}

/// 繞過：第二條控制通道、格式不符、猜編號的 attach 都不能改接向或接走連線
#[tokio::test]
async fn only_one_well_formed_core_decides() {
    let rig = Rig::start().await;
    for bad in [
        json!({"failed": 1}),
        json!({"mode": "primary"}),
        json!({"mode": "upstream", "extra": 1}),
        json!({"init": {}}),
        json!("upstream"),
    ] {
        let mut c = rig.core(bad.clone()).await;
        assert!(matches!(c.lines.next_line().await, Ok(None) | Err(_)), "{bad}");
    }
    assert!(TcpStream::connect(rig.agents).await.is_err());

    let mut core = rig.core(json!({"mode": "local"})).await;
    let mut a = rig.agent().await;
    assert_eq!(ask(&mut a, "1").await, "standby:1");
    let mut other = rig.core(json!({"mode": "off"})).await;
    assert!(matches!(other.lines.next_line().await, Ok(None) | Err(_)));
    assert_eq!(ask(&mut a, "2").await, "standby:2");

    core.send(json!({"mode": "upstream"})).await;
    assert_eq!(ask(&mut a, "3").await, "");
    let mut b = rig.agent().await;
    let id = core.opened().await;
    for guess in [id + 1, id + 1000, u64::MAX] {
        let mut s = rig.attach(guess).await;
        assert_eq!(s.read(&mut [0u8; 1]).await.unwrap_or(0), 0, "{guess}");
    }
    tokio::spawn(echo(rig.attach(id).await, "primary"));
    assert_eq!(ask(&mut b, "4").await, "primary:4");
}
