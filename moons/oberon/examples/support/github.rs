//! 假的 GitHub：GitHub App 的 REST API (oberon 用到的部分) 與 git smart HTTP。token 只對它的 repo 與權限有效，
//! 和真的 GitHub 一樣拒絕其他的。只給測試。

use std::collections::BTreeMap;
use std::io::Write;
use std::net::{SocketAddr, TcpListener};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use super::http::{Req, Resp, base64, decode, git, http_backend, json_resp, not_found, read_request, write_response};

pub struct State {
    /// `{"app_id", "slug", "jwt" (省略時接受任何 JWT), "repos": [{"id", "full_name", "private", "default_branch",
    /// "installed", "protected": [], "rules": {分支: [類型]}, "moved": bool}], "denied": [權限], "pulls": [...]}`
    pub scenario: Value,
    /// bare repo 在 `<dir>/repos/<owner>/<repo>.git`
    pub dir: PathBuf,
    base: String,
    /// token → (repo id, 權限)
    tokens: BTreeMap<String, (u64, Value)>,
    pub log: Vec<Value>,
    next: u64,
}

fn repo<'a>(st: &'a State, path: &str) -> Option<&'a Value> {
    st.scenario["repos"]
        .as_array()?
        .iter()
        .find(|r| r["full_name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(path)))
}

fn error(status: u16, message: &str) -> Resp {
    json_resp(status, json!({"message": message}))
}

/// token 的權限：`need` 為 (權限, 是否要寫入)
fn allowed(st: &State, token: &str, id: u64, need: (&str, bool)) -> bool {
    st.tokens.get(token).is_some_and(|(r, p)| {
        *r == id
            && match p[need.0].as_str() {
                Some("write") => true,
                Some("read") => !need.1,
                _ => false,
            }
    })
}

fn pull(st: &State, p: &Value, r: &Value) -> Value {
    let n = p["number"].as_u64().unwrap();
    let from = p.get("from").cloned().unwrap_or_else(|| r["id"].clone());
    json!({"number": n, "user": {"login": p["user"]}, "html_url": format!("{}/{}/pull/{n}", st.base, r["full_name"].as_str().unwrap()),
        "head": {"ref": p["head"], "repo": if from.is_null() { Value::Null } else { json!({"id": from}) }},
        "base": {"ref": p["base"]}})
}

fn api(st: &mut State, req: &Req) -> Resp {
    let bearer = req
        .header("Authorization")
        .and_then(|h| h.strip_prefix("Bearer "))
        .unwrap_or_default()
        .to_string();
    let jwt_ok = bearer.split('.').count() == 3 && st.scenario["jwt"].as_str().is_none_or(|j| j == bearer);
    let body = req.json();
    let seg: Vec<String> = req.path.trim_start_matches('/').split('/').map(decode).collect();
    let seg: Vec<&str> = seg.iter().map(String::as_str).collect();
    st.log
        .push(json!({"method": req.method, "path": req.path, "query": req.query, "body": body}));
    match (req.method.as_str(), seg.as_slice()) {
        ("GET", ["app"]) if jwt_ok => json_resp(200, json!({"id": st.scenario["app_id"], "slug": st.scenario["slug"]})),
        ("GET", ["repos", o, n, "installation"]) if jwt_ok => match repo(st, &format!("{o}/{n}")) {
            Some(r) if r["moved"] == true => Resp {
                status: 301,
                headers: vec![("Location".into(), format!("{}/repositories/{}", st.base, r["id"]))],
                body: vec![],
            },
            Some(r) if r["installed"] != false => json_resp(200, json!({"id": 5000 + r["id"].as_u64().unwrap()})),
            _ => not_found(),
        },
        ("POST", ["app", "installations", _, "access_tokens"]) if st.scenario["token_status"].is_u64() => {
            error(st.scenario["token_status"].as_u64().unwrap() as u16, "try later")
        }
        ("POST", ["app", "installations", i, "access_tokens"]) if jwt_ok => {
            let id = i.parse::<u64>().unwrap_or(0).saturating_sub(5000);
            let Some(r) = st.scenario["repos"].as_array().unwrap().iter().find(|r| r["id"] == id) else {
                return not_found();
            };
            let name = r["full_name"].as_str().unwrap().rsplit('/').next().unwrap();
            // 一定要指定恰好一個 repo 與權限
            if !(body["repository_ids"] == json!([id]) || body["repositories"] == json!([name]))
                || !body["permissions"].is_object()
            {
                return error(422, "repository is not accessible");
            }
            let denied = st.scenario["denied"].as_array().cloned().unwrap_or_default();
            if denied
                .iter()
                .any(|d| body["permissions"].get(d.as_str().unwrap()).is_some())
            {
                return error(422, "The permissions requested are not granted to this installation.");
            }
            st.next += 1;
            let token = format!("ghs_{:036}", st.next);
            st.tokens.insert(token.clone(), (id, body["permissions"].clone()));
            json_resp(201, json!({"token": token, "expires_at": "2099-01-01T00:00:00Z"}))
        }
        (method, ["repos", o, n, rest @ ..]) => {
            let Some(r) = repo(st, &format!("{o}/{n}")).cloned() else {
                return not_found();
            };
            let id = r["id"].as_u64().unwrap();
            let has = |what: &str, write: bool| allowed(st, &bearer, id, (what, write));
            let bare = st.dir.join(format!("repos/{}.git", r["full_name"].as_str().unwrap()));
            let tip = |b: &str| git(&bare, &["rev-parse", "--verify", "-q", &format!("refs/heads/{b}")]);
            match (method, rest) {
                ("GET", []) if has("metadata", false) => {
                    let mut v = r.clone();
                    let url = format!("{}/{}.git", st.base, r["full_name"].as_str().unwrap());
                    v["clone_url"] = r.get("clone_url").cloned().unwrap_or(json!(url));
                    json_resp(200, v)
                }
                ("GET", ["branches", b]) if has("contents", false) => match tip(b) {
                    Some(sha) => {
                        let protected = r["protected"].as_array().is_some_and(|l| l.contains(&json!(b)));
                        json_resp(200, json!({"name": b, "commit": {"sha": sha}, "protected": protected}))
                    }
                    None => not_found(),
                },
                ("GET", ["git", "ref", "heads", b]) if has("contents", false) => match tip(b) {
                    Some(sha) => json_resp(200, json!({"ref": format!("refs/heads/{b}"), "object": {"sha": sha}})),
                    None => not_found(),
                },
                // 免費方案的私有 repo：`rules_denied` 為 403 的訊息
                ("GET", ["rules", "branches", _]) if r["rules_denied"].is_string() => {
                    error(403, r["rules_denied"].as_str().unwrap())
                }
                ("GET", ["rules", "branches", b]) if has("metadata", false) => {
                    let rules = r["rules"][*b].as_array().cloned().unwrap_or_default();
                    json_resp(200, rules.iter().map(|t| json!({"type": t})).collect())
                }
                ("GET", ["compare", range]) if has("contents", false) => {
                    let Some((base, head)) = range.split_once("...") else {
                        return not_found();
                    };
                    let (Some(base), Some(head)) = (tip(base), tip(head)) else {
                        return not_found();
                    };
                    let range = format!("{base}..{head}");
                    let out = git(&bare, &["log", "--reverse", "--format=%B%x00", &range]).unwrap_or_default();
                    let all: Vec<Value> = out
                        .split('\0')
                        .map(str::trim)
                        .filter(|m| !m.is_empty())
                        .map(|m| json!({"commit": {"message": m}}))
                        .collect();
                    json_resp(200, json!({"total_commits": all.len(), "commits": all}))
                }
                ("GET", ["pulls"]) if has("pull_requests", false) => {
                    let head = req.query("head").unwrap_or_default();
                    let branch = head.split_once(':').map_or("", |(_, b)| b).to_string();
                    let all = st.scenario["pulls"].as_array().cloned().unwrap_or_default();
                    json_resp(
                        200,
                        all.iter()
                            .filter(|p| p["repo"] == r["full_name"] && p["head"] == branch.as_str())
                            .map(|p| pull(st, p, &r))
                            .collect(),
                    )
                }
                ("POST", ["pulls"]) if has("pull_requests", true) => {
                    st.next += 1;
                    let p = json!({"repo": r["full_name"], "number": st.next, "head": body["head"], "base": body["base"],
                        "user": format!("{}[bot]", st.scenario["slug"].as_str().unwrap())});
                    let out = pull(st, &p, &r);
                    if !st.scenario["pulls"].is_array() {
                        st.scenario["pulls"] = json!([]);
                    }
                    st.scenario["pulls"].as_array_mut().unwrap().push(p);
                    json_resp(201, out)
                }
                _ => error(403, "Resource not accessible by integration"),
            }
        }
        _ => error(401, "Bad credentials"),
    }
}

/// `x-access-token:<token>`；推送要有 `contents: write`，改到 workflow 另要 `workflows: write`
fn git_http(st: &mut State, req: &Req) -> Resp {
    let path = req.path.trim_start_matches('/');
    let full = path.split(".git/").next().unwrap_or_default().to_string();
    let push = req.path.ends_with("/git-receive-pack") || req.query.contains("git-receive-pack");
    let basic = req.header("Authorization").unwrap_or_default().to_string();
    let id = repo(st, &full).and_then(|r| r["id"].as_u64()).unwrap_or(0);
    let token = st
        .tokens
        .keys()
        .find(|t| basic == format!("Basic {}", base64(format!("x-access-token:{t}").as_bytes())))
        .cloned()
        .unwrap_or_default();
    if !allowed(st, &token, id, ("contents", push)) {
        let mut r = error(401, "Bad credentials");
        r.headers
            .push(("WWW-Authenticate".into(), "Basic realm=\"fake\"".into()));
        return r;
    }
    // JWT 在 git 開始讀取時到期
    if !push && st.scenario["jwt_expires_on_fetch"] == true {
        st.scenario["jwt"] = json!("expired");
    }
    if req.path.ends_with("/git-receive-pack") {
        let perms = st.tokens[&token].1.clone();
        st.log
            .push(json!({"git": "receive-pack", "path": req.path, "permissions": perms}));
    }
    http_backend(&st.dir.join("repos"), "app", req)
}

/// 啟動伺服器 (背景 thread)
pub fn start(listen: &str, dir: PathBuf, scenario: Value) -> (SocketAddr, Arc<Mutex<State>>) {
    let listener = TcpListener::bind(listen).expect("bind");
    let addr = listener.local_addr().expect("local addr");
    let state = Arc::new(Mutex::new(State {
        scenario,
        dir,
        base: format!("http://{addr}"),
        tokens: BTreeMap::new(),
        log: vec![],
        next: 100,
    }));
    let shared = state.clone();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let state = shared.clone();
            std::thread::spawn(move || {
                let Ok(Some(req)) = read_request(&mut stream) else {
                    return;
                };
                let mut st = state.lock().unwrap();
                let resp = if req.path == "/__log" {
                    json_resp(200, Value::Array(st.log.clone()))
                } else if req.path.contains(".git/") {
                    git_http(&mut st, &req)
                } else {
                    api(&mut st, &req)
                };
                drop(st);
                let _ = write_response(&mut stream, resp);
                let _ = stream.flush();
            });
        }
    });
    (addr, state)
}
