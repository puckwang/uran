//! 整合測試用的假 GitLab：GitLab REST API (oberon 用到的部分) 加上 `git http-backend` 的 git smart HTTP。
//!
//! 只給測試：不在 `src/` (不會編進 oberon、不會內嵌進 uran)，正式 image 也不包含。只用 std 與 serde_json。
//!
//! ```text
//! fake_gitlab --listen 127.0.0.1:0 --state <dir> --base-url http://127.0.0.1:<port>
//! ```
//!
//! - `<dir>/scenario.json`：token、使用者、專案、To-Do、MR、Issue、留言、label、受保護分支
//! - `<dir>/repos/<path>.git`：bare repo (由測試建立；`http.receivepack=true` 才能 push)
//! - 啟動後第一行輸出 `listening <addr>`
//! - `GET /__log`：收到的寫入請求 (留言、MR、label、approve、push、mark_as_done)，供測試驗證
//!
//! 每個連線只處理一個請求 (`Connection: close`)。

use std::collections::HashSet;
use std::io::Write;
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

#[path = "support/http.rs"]
mod http;
use http::{Req, Resp, base64, decode, git, http_backend, json_resp, not_found, read_request, write_response};

struct State {
    scenario: Value,
    dir: PathBuf,
    base: String,
    token: String,
    log: Vec<Value>,
    posted_notes: Vec<Value>,
    /// 未發布的 draft note (bulk_publish 與單則 publish 時移到 `posted_notes`，DELETE 時刪除)
    drafts: Vec<Value>,
    created_mrs: Vec<Value>,
    done: HashSet<u64>,
    next_id: u64,
}

impl State {
    fn list(&self, key: &str) -> Vec<Value> {
        self.scenario[key].as_array().cloned().unwrap_or_default()
    }

    fn user(&self, name: &str) -> Value {
        let id = self
            .list("users")
            .iter()
            .find(|u| u["username"] == name)
            .and_then(|u| u["id"].as_u64())
            .unwrap_or(0);
        json!({"id": id, "username": name})
    }

    fn bot(&self) -> String {
        self.scenario["bot"].as_str().unwrap_or("uran-bot").to_string()
    }

    fn project(&self, id: u64) -> Option<Value> {
        self.list("projects").into_iter().find(|p| p["id"] == id)
    }

    fn repo(&self, id: u64) -> Option<PathBuf> {
        let p = self.project(id)?;
        Some(self.dir.join("repos").join(format!("{}.git", p["path"].as_str()?)))
    }

    fn id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    fn record(&mut self, req: &Req, extra: Value) {
        let mut v = json!({"method": req.method, "path": req.path, "body": req.json()});
        if let (Value::Object(m), Value::Object(e)) = (&mut v, extra) {
            m.extend(e);
        }
        self.log.push(v);
    }

    fn mr(&self, project: u64, iid: u64) -> Option<Value> {
        let m = self
            .list("mrs")
            .into_iter()
            .chain(self.created_mrs.iter().cloned())
            .find(|m| m["project"] == project && m["iid"] == iid)?;
        let repo = self.repo(project)?;
        let head = git(&repo, &["rev-parse", &format!("refs/merge-requests/{iid}/head")]).or_else(|| {
            git(
                &repo,
                &["rev-parse", &format!("refs/heads/{}", m["source_branch"].as_str()?)],
            )
        })?;
        let target = format!("refs/heads/{}", m["target_branch"].as_str()?);
        let base = git(&repo, &["merge-base", &target, &head]).unwrap_or_else(|| head.clone());
        Some(json!({
            "iid": iid, "title": m["title"], "description": m["description"], "state": "opened",
            "author": self.user(m["author"].as_str().unwrap_or("")),
            "sha": head, "source_branch": m["source_branch"], "target_branch": m["target_branch"],
            "source_project_id": project,
            "web_url": format!("{}/{}/-/merge_requests/{iid}", self.base, self.project(project)?["path"].as_str()?),
            "diff_refs": {"base_sha": base, "head_sha": head, "start_sha": base},
            // scenario 的 MR 可指定 `changes_count` (字串，例如 "1000+")；沒有時為 null (GitLab 尚未計算)
            "changes_count": m["changes_count"],
            "detailed_merge_status": "mergeable",
        }))
    }

    fn notes(&self, project: u64, kind: &str, iid: u64) -> Vec<Value> {
        self.list("notes")
            .into_iter()
            .chain(self.posted_notes.iter().cloned())
            .filter(|n| n["project"] == project && n["kind"] == kind && n["iid"] == iid)
            .map(|n| {
                json!({"id": n["id"], "body": n["body"], "author": self.user(n["author"].as_str().unwrap_or("")),
                       "created_at": n["created_at"], "system": n["system"].as_bool().unwrap_or(false)})
            })
            .collect()
    }
}

fn page(req: &Req, items: Vec<Value>) -> Resp {
    let p = req.query("page").and_then(|p| p.parse::<u64>().ok()).unwrap_or(1);
    json_resp(200, Value::Array(if p <= 1 { items } else { vec![] }))
}

fn api(st: &mut State, req: &Req) -> Resp {
    if req.header("PRIVATE-TOKEN") != Some(st.token.as_str()) {
        return json_resp(401, json!({"message": "401 Unauthorized"}));
    }
    let rest = req.path.trim_start_matches("/api/v4/");
    let seg: Vec<String> = rest.split('/').map(decode).collect();
    let s: Vec<&str> = seg.iter().map(String::as_str).collect();
    let num = |x: &str| x.parse::<u64>().ok();
    let m = req.method.as_str();
    match (m, s.as_slice()) {
        // token 的擁有者 (scenario 的 bot)
        ("GET", ["user"]) => json_resp(200, st.user(&st.bot())),
        ("GET", ["todos"]) => {
            let items = st
                .list("todos")
                .into_iter()
                .filter(|t| t["id"].as_u64().is_some_and(|id| !st.done.contains(&id)))
                .collect();
            page(req, items)
        }
        ("POST", ["todos", id, "mark_as_done"]) => {
            if let Some(id) = num(id) {
                st.done.insert(id);
            }
            st.record(req, json!({}));
            json_resp(200, json!({}))
        }
        // id 或 URL 編碼的路徑 (`g%2Fp`)
        ("GET", ["projects", pid]) => match num(pid).and_then(|p| st.project(p)).or_else(|| {
            let path = pid.replace("%2F", "/").replace("%2f", "/");
            st.list("projects").into_iter().find(|p| p["path"] == path.as_str())
        }) {
            Some(p) => json_resp(
                200,
                json!({"id": p["id"], "path_with_namespace": p["path"], "default_branch": p["default_branch"],
                       "ci_config_path": p["ci_config_path"],
                       "http_url_to_repo": format!("{}/{}.git", st.base, p["path"].as_str().unwrap_or(""))}),
            ),
            None => not_found(),
        },
        ("GET", ["projects", pid, "members", "all", uid]) => st
            .list("members")
            .into_iter()
            .find(|x| Some(&x["project"]) == num(pid).map(Value::from).as_ref() && x["user"] == num(uid).unwrap_or(0))
            .map(|x| json_resp(200, json!({"access_level": x["access_level"], "state": "active"})))
            .unwrap_or_else(not_found),
        // 跨專案的 MR：全域或群組 (含子群組)，依 `reviewer`、`author` 篩選
        ("GET", ["merge_requests"]) | ("GET", ["groups", _, "merge_requests"]) => {
            let group = (s[0] == "groups").then(|| format!("{}/", s[1]));
            let (reviewer, author) = (req.query("reviewer_username"), req.query("author_username"));
            let items = st
                .list("mrs")
                .into_iter()
                .filter(|x| reviewer.as_ref().is_none_or(|u| x["reviewer"] == u.as_str()))
                .filter(|x| author.as_ref().is_none_or(|u| x["author"] == u.as_str()))
                .filter_map(|x| {
                    let (pid, iid) = (x["project"].as_u64()?, x["iid"].as_u64()?);
                    let path = st.project(pid)?["path"].as_str()?.to_string();
                    if group.as_ref().is_some_and(|g| !path.starts_with(g.as_str())) {
                        return None;
                    }
                    let mut m = st
                        .mr(pid, iid)
                        .unwrap_or_else(|| json!({"iid": iid, "title": x["title"]}));
                    m["project_id"] = json!(pid);
                    m["references"] = json!({"full": format!("{path}!{iid}")});
                    Some(m)
                })
                .collect();
            page(req, items)
        }
        ("GET", ["projects", pid, "merge_requests"]) => {
            let pid = num(pid).unwrap_or(0);
            let src = req.query("source_branch").unwrap_or_default();
            let bot = st.user(&st.bot());
            // scenario 的 MR (作者為 scenario 指定；`source_project` 為 fork 的來源專案) 與 bot 開的 MR
            let items = st
                .list("mrs")
                .into_iter()
                .filter(|x| x["project"] == pid && x["source_branch"] == src.as_str())
                .map(|x| {
                    json!({"iid": x["iid"], "author": st.user(x["author"].as_str().unwrap_or("")),
                        "source_project_id": x.get("source_project").cloned().unwrap_or(json!(pid)),
                        "target_branch": x["target_branch"].as_str().unwrap_or("main")})
                })
                .chain(
                    st.created_mrs
                        .iter()
                        .filter(|x| x["project"] == pid && x["source_branch"] == src.as_str())
                        .map(|x| {
                            json!({"iid": x["iid"], "author": bot, "source_project_id": pid,
                                "target_branch": x["target_branch"].as_str().unwrap_or("main")})
                        }),
                )
                .collect();
            page(req, items)
        }
        ("POST", ["projects", pid, "merge_requests"]) => {
            let pid = num(pid).unwrap_or(0);
            let b = req.json();
            let iid = 100 + st.created_mrs.len() as u64 + 1;
            st.created_mrs.push(json!({
                "project": pid, "iid": iid, "title": b["title"], "description": b["description"],
                "author": st.bot(), "source_branch": b["source_branch"], "target_branch": b["target_branch"],
            }));
            st.record(req, json!({"iid": iid}));
            let path = st
                .project(pid)
                .map(|p| p["path"].as_str().unwrap_or("").to_string())
                .unwrap_or_default();
            json_resp(
                201,
                json!({"iid": iid, "web_url": format!("{}/{path}/-/merge_requests/{iid}", st.base)}),
            )
        }
        ("GET", ["projects", pid, "merge_requests", iid]) => match (num(pid), num(iid)) {
            (Some(p), Some(i)) => st.mr(p, i).map(|v| json_resp(200, v)).unwrap_or_else(not_found),
            _ => not_found(),
        },
        // scenario 的 `pipelines`：`{project, mr, id, status, sha}`；`jobs`：`{pipeline, id, name, stage, status, log}`
        ("GET", ["projects", pid, "merge_requests", iid, "pipelines"]) => {
            let items = st
                .list("pipelines")
                .into_iter()
                .filter(|p| p["project"].as_u64() == num(pid) && p["mr"].as_u64() == num(iid))
                .map(|p| json!({"id": p["id"], "project_id": p["project"], "status": p["status"], "sha": p["sha"]}))
                .collect();
            page(req, items)
        }
        ("POST", ["projects", pid, "merge_requests", _, "pipelines"])
        | ("POST", ["projects", pid, "pipelines", _, "retry"]) => {
            st.record(req, json!({}));
            json_resp(
                201,
                json!({"id": 900, "project_id": num(pid), "status": "pending", "sha": ""}),
            )
        }
        ("GET", ["projects", pid, "jobs", id]) => st
            .list("jobs")
            .into_iter()
            .find(|j| j["id"].as_u64() == num(id))
            .and_then(|j| {
                let p = st.list("pipelines").into_iter().find(|p| p["id"] == j["pipeline"])?;
                (p["project"].as_u64() == num(pid)).then(|| {
                    json_resp(
                        200,
                        json!({"id": j["id"], "name": j["name"], "stage": j["stage"], "status": j["status"],
                               "pipeline": {"id": p["id"], "project_id": p["project"], "sha": p["sha"]}}),
                    )
                })
            })
            .unwrap_or_else(not_found),
        ("GET", ["projects", _, "jobs", id, "trace"]) => st
            .list("jobs")
            .into_iter()
            .find(|j| j["id"].as_u64() == num(id))
            .map(|j| json_resp(200, j["log"].clone()))
            .unwrap_or_else(not_found),
        ("GET", ["projects", pid, "uploads", secret, name]) => st
            .list("uploads")
            .into_iter()
            .find(|u| u["project"].as_u64() == num(pid) && u["secret"] == *secret && u["name"] == *name)
            .map(|u| Resp {
                status: 200,
                headers: vec![("Content-Type".into(), "application/octet-stream".into())],
                body: u["bytes"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|b| b.as_u64().map(|b| b as u8))
                    .collect(),
            })
            .unwrap_or_else(not_found),
        ("GET", ["projects", pid, "merge_requests", iid, "commits"]) => {
            let (Some(p), Some(i)) = (num(pid), num(iid)) else {
                return not_found();
            };
            let (Some(mr), Some(repo)) = (st.mr(p, i), st.repo(p)) else {
                return not_found();
            };
            let range = format!(
                "{}..{}",
                mr["diff_refs"]["base_sha"].as_str().unwrap_or(""),
                mr["sha"].as_str().unwrap_or("")
            );
            let commits = git(&repo, &["rev-list", &range])
                .unwrap_or_default()
                .lines()
                .map(|c| {
                    json!({"id": c, "author_email": git(&repo, &["show", "-s", "--format=%ae", c]).unwrap_or_default(),
                           "message": git(&repo, &["show", "-s", "--format=%B", c]).unwrap_or_default()})
                })
                .collect();
            page(req, commits)
        }
        ("GET", ["projects", pid, kind @ ("merge_requests" | "issues"), iid, "notes"]) => {
            let notes = st.notes(num(pid).unwrap_or(0), kind, num(iid).unwrap_or(0));
            page(req, notes)
        }
        (
            "GET",
            [
                "projects",
                pid,
                kind @ ("merge_requests" | "issues"),
                iid,
                "discussions",
            ],
        ) => {
            let d = st
                .notes(num(pid).unwrap_or(0), kind, num(iid).unwrap_or(0))
                .into_iter()
                .map(|n| json!({"notes": [n]}))
                .collect();
            page(req, d)
        }
        (
            "POST",
            [
                "projects",
                pid,
                kind @ ("merge_requests" | "issues"),
                iid,
                what @ ("notes" | "discussions"),
            ],
        ) => {
            let id = st.id();
            let b = req.json();
            st.posted_notes.push(json!({
                "project": num(pid).unwrap_or(0), "kind": kind, "iid": num(iid).unwrap_or(0), "id": id,
                "author": st.bot(), "body": b["body"], "created_at": "2026-11-28T00:00:00Z",
            }));
            st.record(req, json!({"note_id": id}));
            if *what == "notes" {
                json_resp(201, json!({"id": id}))
            } else {
                json_resp(201, json!({"notes": [{"id": id}]}))
            }
        }
        ("POST", ["projects", pid, "merge_requests", iid, "draft_notes"]) => {
            let id = st.id();
            let b = req.json();
            st.drafts.push(json!({
                "project": num(pid).unwrap_or(0), "kind": "merge_requests", "iid": num(iid).unwrap_or(0), "id": id,
                "author": st.bot(), "body": b["note"], "created_at": "2026-11-28T00:00:00Z",
            }));
            st.record(req, json!({"draft_id": id}));
            json_resp(201, json!({"id": id}))
        }
        ("GET", ["projects", pid, "merge_requests", iid, "draft_notes"]) => {
            let (p, i) = (num(pid).unwrap_or(0), num(iid).unwrap_or(0));
            let mine: Vec<Value> = st
                .drafts
                .iter()
                .filter(|d| d["project"] == p && d["iid"] == i)
                .map(|d| json!({"id": d["id"], "note": d["body"]}))
                .collect();
            json_resp(200, Value::Array(mine))
        }
        ("POST", ["projects", pid, "merge_requests", iid, "draft_notes", "bulk_publish"]) => {
            let (p, i) = (num(pid).unwrap_or(0), num(iid).unwrap_or(0));
            let (mine, rest): (Vec<Value>, Vec<Value>) = std::mem::take(&mut st.drafts)
                .into_iter()
                .partition(|d| d["project"] == p && d["iid"] == i);
            st.drafts = rest;
            st.posted_notes.extend(mine);
            st.record(req, json!({}));
            Resp {
                status: 204,
                headers: vec![],
                body: Vec::new(),
            }
        }
        ("PUT", ["projects", pid, "merge_requests", iid, "draft_notes", did, "publish"]) => {
            let (p, i, d) = (num(pid).unwrap_or(0), num(iid).unwrap_or(0), num(did).unwrap_or(0));
            let Some(at) = st
                .drafts
                .iter()
                .position(|x| x["project"] == p && x["iid"] == i && x["id"] == d)
            else {
                return json_resp(404, json!({"message": "404 Not found"}));
            };
            let draft = st.drafts.remove(at);
            st.posted_notes.push(draft);
            st.record(req, json!({}));
            Resp {
                status: 204,
                headers: vec![],
                body: Vec::new(),
            }
        }
        ("DELETE", ["projects", pid, "merge_requests", iid, "draft_notes", did]) => {
            let (p, i, d) = (num(pid).unwrap_or(0), num(iid).unwrap_or(0), num(did).unwrap_or(0));
            let Some(at) = st
                .drafts
                .iter()
                .position(|x| x["project"] == p && x["iid"] == i && x["id"] == d)
            else {
                return json_resp(404, json!({"message": "404 Not found"}));
            };
            st.drafts.remove(at);
            st.record(req, json!({}));
            Resp {
                status: 204,
                headers: vec![],
                body: Vec::new(),
            }
        }
        ("GET", ["projects", _, "merge_requests", _, "diffs"]) => json_resp(200, json!([])),
        ("GET", ["projects", _, "merge_requests", _, "approvals"]) => {
            json_resp(200, json!({"approved_by": [], "approvals_left": 0}))
        }
        // 同 GitLab：`sha` 不是目前的 HEAD 時回 409
        ("PUT", ["projects", pid, "merge_requests", iid, "merge"]) => {
            let mr = st.mr(num(pid).unwrap_or(0), num(iid).unwrap_or(0));
            let same = mr.is_some_and(|m| m["sha"].is_string() && m["sha"] == req.json()["sha"]);
            st.record(req, json!({}));
            if same {
                json_resp(200, json!({"state": "merged"}))
            } else {
                json_resp(409, json!({"message": "SHA does not match HEAD of source branch"}))
            }
        }
        ("POST", ["projects", _, "merge_requests", _, "approve" | "unapprove"]) => {
            st.record(req, json!({}));
            json_resp(201, json!({}))
        }
        ("GET", ["projects", pid, "issues", iid]) => st
            .list("issues")
            .into_iter()
            .find(|x| Some(&x["project"]) == num(pid).map(Value::from).as_ref() && x["iid"] == num(iid).unwrap_or(0))
            .map(|x| {
                json_resp(
                    200,
                    json!({"iid": x["iid"], "title": x["title"], "description": x["description"], "state": "opened",
                           "author": st.user(x["author"].as_str().unwrap_or("")), "web_url": "",
                           "confidential": x["confidential"].as_bool().unwrap_or(false)}),
                )
            })
            .unwrap_or_else(not_found),
        ("PUT", ["projects", _, "issues" | "merge_requests", _]) => {
            st.record(req, json!({}));
            json_resp(200, json!({}))
        }
        ("GET", ["projects", pid, "repository", "branches", branch]) => {
            let Some(repo) = num(pid).and_then(|p| st.repo(p)) else {
                return not_found();
            };
            match git(&repo, &["rev-parse", "--verify", "-q", &format!("refs/heads/{branch}")]) {
                // scenario 的 `protected_branches` 列出的分支為受保護
                Some(sha) => {
                    let protected = st
                        .list("protected_branches")
                        .iter()
                        .any(|b| b["project"] == num(pid).unwrap_or(0) && b["name"] == *branch);
                    json_resp(
                        200,
                        json!({"name": branch, "commit": {"id": sha}, "protected": protected}),
                    )
                }
                None => not_found(),
            }
        }
        // `ref_name` 為 `<目標>..<分支>`；由新到舊
        ("GET", ["projects", pid, "repository", "commits"]) => {
            let Some(repo) = num(pid).and_then(|p| st.repo(p)) else {
                return not_found();
            };
            let range = req.query("ref_name").unwrap_or_default();
            let Some(out) = git(&repo, &["log", "--format=%H%n%B%x00", &range]) else {
                return not_found();
            };
            let list = out.split('\0').filter_map(|c| c.trim().split_once('\n'));
            json_resp(
                200,
                list.map(|(id, message)| json!({"id": id, "message": message}))
                    .collect(),
            )
        }
        ("GET", ["projects", pid, "labels"]) => {
            let pid = num(pid).unwrap_or(0);
            // `search`：名稱含這個字串 (不分大小寫)，與 GitLab 相同
            let search = req.query("search").unwrap_or_default().to_lowercase();
            let items = st
                .list("labels")
                .into_iter()
                .filter(|l| l["project"] == pid)
                .filter(|l| l["name"].as_str().unwrap_or("").to_lowercase().contains(&search))
                .map(|l| json!({"name": l["name"]}))
                .collect();
            page(req, items)
        }
        ("GET", ["projects", pid, "milestones"]) => {
            let pid = num(pid).unwrap_or(0);
            let search = req.query("search").unwrap_or_default().to_lowercase();
            let items = st
                .list("milestones")
                .into_iter()
                .filter(|m| m["project"] == pid)
                .filter(|m| m["title"].as_str().unwrap_or("").to_lowercase().contains(&search))
                .collect();
            page(req, items)
        }
        _ => not_found(),
    }
}

/// git smart HTTP：`git http-backend` (CGI)。bot 的 token 以 `Authorization: Basic oauth2:<token>` 驗證。
fn git_http(st: &mut State, req: &Req) -> Resp {
    let want = format!("Basic {}", base64(format!("oauth2:{}", st.token).as_bytes()));
    if req.header("Authorization") != Some(want.as_str()) {
        return Resp {
            status: 401,
            headers: vec![("WWW-Authenticate".into(), "Basic realm=\"fake\"".into())],
            body: vec![],
        };
    }
    let resp = http_backend(&st.dir.join("repos"), &st.bot(), req);
    if req.path.ends_with("/git-receive-pack") {
        st.record(req, json!({"git": "receive-pack"}));
    }
    resp
}

fn handle(mut stream: TcpStream, state: Arc<Mutex<State>>) {
    let Ok(Some(req)) = read_request(&mut stream) else {
        return;
    };
    let resp = {
        let mut st = state.lock().unwrap();
        if req.path == "/__log" {
            json_resp(200, Value::Array(st.log.clone()))
        } else if req.path == "/healthz" {
            json_resp(200, json!({"ok": true}))
        } else if req.path.starts_with("/api/v4/") {
            api(&mut st, &req)
        } else if req.path.ends_with("/info/refs")
            || req.path.ends_with("/git-upload-pack")
            || req.path.ends_with("/git-receive-pack")
        {
            git_http(&mut st, &req)
        } else {
            not_found()
        }
    };
    let _ = write_response(&mut stream, resp);
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let arg = |name: &str| {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    let listen = arg("--listen").unwrap_or_else(|| "127.0.0.1:0".into());
    let dir = PathBuf::from(arg("--state").expect("--state <dir>"));
    let text = std::fs::read_to_string(dir.join("scenario.json")).expect("scenario.json");
    let scenario: Value = serde_json::from_str(&text).expect("scenario.json is not JSON");
    let listener = TcpListener::bind(&listen).expect("bind");
    let addr = listener.local_addr().expect("local addr");
    let base = arg("--base-url").unwrap_or_else(|| format!("http://{addr}"));
    let token = scenario["token"].as_str().expect("scenario.token").to_string();
    println!("listening {addr}");
    let _ = std::io::stdout().flush();
    let state = Arc::new(Mutex::new(State {
        scenario,
        dir,
        base,
        token,
        log: vec![],
        posted_notes: vec![],
        drafts: vec![],
        created_mrs: vec![],
        done: HashSet::new(),
        next_id: 1000,
    }));
    for stream in listener.incoming().flatten() {
        let state = state.clone();
        std::thread::spawn(move || handle(stream, state));
    }
}
