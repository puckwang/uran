//! 整合測試共用：實際啟動的 proxy 與它的稽核紀錄。

use std::net::SocketAddr;
use std::time::Duration;

use portia::audit::{Audit, Event};
use portia::config::Config;
use portia::{AppState, app};
use tokio::sync::mpsc::Receiver;

pub struct Proxy {
    pub base: String,
    pub events: Receiver<Event>,
    pub http: reqwest::Client,
}

impl Proxy {
    /// 啟動 proxy；`server.public_url` 自動設為實際監聽位址。
    pub async fn start(toml: &str) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let public = format!("public_url = \"http://{addr}\"\n");
        let text = if toml.contains("[server]\n") {
            toml.replacen("[server]\n", &format!("[server]\n{public}"), 1)
        } else {
            format!("[server]\n{public}{toml}")
        };
        let cfg = Config::parse(&text).expect("config");
        let (audit, events) = Audit::channel();
        let state = AppState::new(&cfg, audit).expect("state");
        tokio::spawn(async move {
            axum::serve(listener, app(state).into_make_service_with_connect_info::<SocketAddr>())
                .await
                .unwrap();
        });
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        Self {
            base: format!("http://{addr}"),
            events,
            http,
        }
    }

    pub async fn get(&self, path: &str) -> reqwest::Response {
        self.http.get(format!("{}{path}", self.base)).send().await.unwrap()
    }

    pub async fn event(&mut self) -> Event {
        tokio::time::timeout(Duration::from_secs(5), self.events.recv())
            .await
            .expect("audit event timeout")
            .expect("audit channel closed")
    }
}
