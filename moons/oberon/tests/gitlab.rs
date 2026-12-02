//! 以 wiremock 模擬 GitLab：輪詢條件、權限、redirect、token 不外洩，以及控制通道。

use std::time::Duration;

use oberon::config::Init;
use oberon::control::Link;
use oberon::git::Git;
use oberon::gitlab::{GitLab, Kind};
use oberon::poll;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use wiremock::matchers::{body_json, header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

const TOKEN: &str = "glpat-integration-secret";

fn cfg(url: &str) -> Init {
    serde_json::from_value(json!({
        "url": url, "token": TOKEN, "trusted_users": ["alice", "bob"],
        "bot_username": "uran-bot", "branch_prefix": "uran/",
        "scope": {"project_ids": [7], "project_paths": [], "groups": []},
        "allow": {"review_mr": true, "process_issue": true, "comment": true, "issue_update": true,
                  "clone": true, "push": true, "create_mr": true, "approve": false},
        "mr": {"allow_untrusted_creators": false, "label": ""},
        "issue": {"allow_untrusted_creators": false, "label": ""},
        "keep_repo_claude": ["claude_md"],
        "poll_secs": 60, "since": "2026-11-01T00:00:00Z", "internal_notes": true
    }))
    .unwrap()
}

fn todo(id: u64, author_id: u64, author: &str, target: &str, action: &str) -> Value {
    json!({
        "id": id, "action_name": action, "author": {"id": author_id, "username": author},
        "target_type": target, "target": {"iid": 3, "title": "Fix the bug"},
        "project": {"id": 7, "path_with_namespace": "g/p"}, "created_at": "2026-11-02T00:00:00Z",
        "target_url": "https://gitlab.example.com/g/p/-/merge_requests/3#note_5"
    })
}

async fn server() -> MockServer {
    let s = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/v4/user"))
        .and(header("PRIVATE-TOKEN", TOKEN))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"id": 99, "username": "uran-bot"})))
        .mount(&s)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v4/todos"))
        .and(query_param("state", "pending"))
        .and(header("PRIVATE-TOKEN", TOKEN))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            todo(1, 10, "alice", "MergeRequest", "review_requested"),
            todo(2, 11, "bob", "Issue", "assigned"),
            todo(3, 12, "mallory", "MergeRequest", "review_requested"),
        ])))
        .mount(&s)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/7/merge_requests/3"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "iid": 3, "title": "Fix", "state": "opened", "author": {"id": 10, "username": "alice"},
            "sha": "a".repeat(40), "source_branch": "fix", "target_branch": "main"
        })))
        .mount(&s)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/7/members/all/10"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"access_level": 30, "state": "active"})))
        .mount(&s)
        .await;
    // bob 只是 Reporter
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/7/members/all/11"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"access_level": 20, "state": "active"})))
        .mount(&s)
        .await;
    s
}

#[tokio::test]
async fn poll_selects_allowed_developers_only() {
    let s = server().await;
    let c = cfg(&s.uri());
    let gl = GitLab::new_insecure_for_tests(&s.uri(), TOKEN).unwrap();
    let mut mem = poll::Memory::default();
    let out = poll::poll_once(&gl, &c, &mut mem).await.unwrap();
    let tasks = &out.tasks;
    assert_eq!(tasks.len(), 1, "{tasks:?}");
    assert_eq!((tasks[0].todo_id, tasks[0].kind, tasks[0].note_id), (1, "mr", Some(5)));
    assert_eq!((tasks[0].path.as_str(), tasks[0].creator.as_str()), ("g/p", "alice"));
    assert_eq!(out.todos, 3);
    // 略過的原因：bob 只是 Reporter、mallory 不在 trusted_users (只回報代碼與已清除的欄位)
    let reasons: Vec<(u64, poll::Reason)> = out.skipped.iter().map(|k| (k.todo_id, k.reason)).collect();
    assert_eq!(reasons, [(2, poll::Reason::Role), (3, poll::Reason::UntrustedTrigger)]);
    assert_eq!(
        (
            out.skipped[0].kind,
            out.skipped[0].project.as_str(),
            out.skipped[0].iid,
            out.skipped[0].user.as_str()
        ),
        ("issue", "g/p", 3, "bob")
    );
    // 下一次輪詢：同一個 To-Do 不重複回報
    let again = poll::poll_once(&gl, &c, &mut mem).await.unwrap();
    assert!(again.skipped.is_empty(), "{:?}", again.skipped);
    // 新的記憶 (收到新的 init)：重新檢查並回報
    let fresh = poll::poll_once(&gl, &c, &mut poll::Memory::default()).await.unwrap();
    assert_eq!(fresh.skipped.len(), 2);
}

/// token 讀不到成員 (404) 時視為權限不足並回報 role，不是靜默略過
#[tokio::test]
async fn unreadable_membership_is_reported() {
    let s = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/v4/todos"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([todo(
            1,
            10,
            "alice",
            "MergeRequest",
            "mentioned"
        )])))
        .mount(&s)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/7/members/all/10"))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({"message": "404 Not found"})))
        .expect(1)
        .mount(&s)
        .await;
    let gl = GitLab::new_insecure_for_tests(&s.uri(), TOKEN).unwrap();
    let mut mem = poll::Memory::default();
    let out = poll::poll_once(&gl, &cfg(&s.uri()), &mut mem).await.unwrap();
    assert!(out.tasks.is_empty());
    assert_eq!(out.skipped[0].reason, poll::Reason::Role);
    // 記住拒絕：同一份記憶不再查成員 (expect(1))
    let again = poll::poll_once(&gl, &cfg(&s.uri()), &mut mem).await.unwrap();
    assert!(again.tasks.is_empty() && again.skipped.is_empty());
}

#[tokio::test]
async fn untrusted_creators_are_skipped_unless_allowed() {
    let s = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/v4/todos"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([todo(
            1,
            10,
            "alice",
            "MergeRequest",
            "mentioned"
        )])))
        .mount(&s)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/7/members/all/10"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"access_level": 30})))
        .mount(&s)
        .await;
    // MR 是外部的人開的
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/7/merge_requests/3"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "iid": 3, "title": "x", "state": "opened", "author": {"id": 66, "username": "mallory"},
            "sha": "a".repeat(40), "source_branch": "x", "target_branch": "main"
        })))
        .mount(&s)
        .await;
    let gl = GitLab::new_insecure_for_tests(&s.uri(), TOKEN).unwrap();
    let mut c = cfg(&s.uri());
    let out = poll::poll_once(&gl, &c, &mut poll::Memory::default()).await.unwrap();
    assert!(out.tasks.is_empty());
    assert_eq!(out.skipped[0].reason, poll::Reason::UntrustedCreator);
    c.mr.allow_untrusted_creators = true;
    let tasks = poll::poll_once(&gl, &c, &mut poll::Memory::default())
        .await
        .unwrap()
        .tasks;
    assert_eq!(tasks[0].creator, "mallory");
}

/// token 的擁有者必須是 bot_username (大小寫不分)：不同時拒絕 init，錯誤訊息說明原因且不含 token；
/// 讀不到 /user 時也拒絕 (fail closed)
#[tokio::test]
async fn init_requires_the_token_to_belong_to_the_bot() {
    for (status, owner, ok) in [
        (200, "URAN-BOT", true),
        (200, "alice", false),
        (200, "uran-bot2", false),
        (200, "uran-bo", false),
        (200, "uran-bot\u{1b}[2J", false),
        (403, "uran-bot", false),
        (401, "uran-bot", false),
    ] {
        let s = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v4/user"))
            .respond_with(ResponseTemplate::new(status).set_body_json(json!({"id": 99, "username": owner})))
            .mount(&s)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let link = Link::new(tmp.path().to_path_buf(), tmp.path().join(".stage"), Git::HTTPS, true);
        let (ours, theirs) = tokio::io::duplex(1 << 20);
        let (r, w) = tokio::io::split(theirs);
        let l2 = link.clone();
        tokio::spawn(async move { l2.attach(r, w).await });
        let (cr, mut cw) = tokio::io::split(ours);
        let mut cr = BufReader::new(cr);
        let init = json!({"id": 1, "op": "init", "args": cfg(&s.uri()).token_json()});
        let v = call(&mut cw, &mut cr, &init.to_string()).await;
        assert_eq!(v["ok"], ok, "{status} {owner}: {v}");
        assert_eq!(link.ready().await.is_some(), ok, "{owner}");
        if !ok {
            let e = v["error"].as_str().unwrap();
            assert!(!e.contains(TOKEN), "token leaked: {e}");
            assert!(!e.contains('\u{1b}'), "control characters: {e:?}");
            if status == 200 {
                assert!(e.contains("bot_username"), "{e}");
            }
        }
    }
}

/// 輪詢結果以事件送給 core；沒有連線時直接丟棄 (不阻塞輪詢)
#[tokio::test]
async fn poll_reports_are_sent_as_events() {
    let tmp = tempfile::tempdir().unwrap();
    let link = Link::new(tmp.path().to_path_buf(), tmp.path().join(".stage"), Git::HTTPS, true);
    link.send_poll_report(&json!({"ok": true})).await;
    let (ours, theirs) = tokio::io::duplex(1 << 20);
    let (r, w) = tokio::io::split(theirs);
    let l2 = link.clone();
    tokio::spawn(async move { l2.attach(r, w).await });
    let (cr, _cw) = tokio::io::split(ours);
    let mut cr = BufReader::new(cr);
    while !link.connected().await {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let report = json!({"ok": true, "todos": 2, "tasks": 0, "skipped": [
        {"todo_id": 5, "reason": "untrusted_trigger", "kind": "mr", "project": "g/p", "iid": 3, "user": "mallory"}
    ]});
    link.send_poll_report(&report).await;
    let mut line = String::new();
    tokio::time::timeout(Duration::from_secs(5), cr.read_line(&mut line))
        .await
        .unwrap()
        .unwrap();
    let v: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(v, json!({"event": "poll", "report": report}));
    // Reason 的序列化名稱 (core 只接受這些代碼)
    let names: Vec<String> = [
        poll::Reason::Action,
        poll::Reason::Disabled,
        poll::Reason::Scope,
        poll::Reason::UntrustedTrigger,
        poll::Reason::BeforeSince,
        poll::Reason::Role,
        poll::Reason::UntrustedCreator,
    ]
    .iter()
    .map(|r| serde_json::to_value(r).unwrap().as_str().unwrap().to_string())
    .collect();
    assert_eq!(
        names,
        [
            "action",
            "disabled",
            "scope",
            "untrusted_trigger",
            "before_since",
            "role",
            "untrusted_creator"
        ]
    );
}

#[tokio::test]
async fn redirects_are_not_followed_and_token_is_not_leaked() {
    let s = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/v4/todos"))
        .respond_with(ResponseTemplate::new(302).insert_header("Location", "https://evil.example/steal"))
        .mount(&s)
        .await;
    let gl = GitLab::new_insecure_for_tests(&s.uri(), TOKEN).unwrap();
    let err = gl.todos().await.unwrap_err();
    assert!(err.contains("HTTP 302"), "{err}");
    assert!(!err.contains(TOKEN));
    // 正式的 client 只接受 https
    let gl = GitLab::new(&s.uri(), TOKEN).unwrap();
    let err = gl.todos().await.unwrap_err();
    assert!(!err.contains(TOKEN), "{err}");
}

#[tokio::test]
async fn foreign_repository_url_is_refused_before_cloning() {
    let s = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/7"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": 7, "http_url_to_repo": "https://evil.example/g/p.git", "default_branch": "main",
            "path_with_namespace": "g/p"
        })))
        .mount(&s)
        .await;
    let gl = GitLab::new_insecure_for_tests(&s.uri(), TOKEN).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let mut c = cfg(&s.uri());
    let req = oberon::checkout::Request {
        agent: "main",
        kind: Kind::Mr,
        project: 7,
        iid: 3,
        note: None,
        slot: Some(oberon::checkout::Slot {
            dir: "gitlab/g/p/1",
            base: None,
        }),
    };
    let err = oberon::checkout::run(&gl, &c, &Git::HTTPS, tmp.path(), &tmp.path().join(".stage"), &req)
        .await
        .unwrap_err();
    assert!(err.contains("not under the configured GitLab"), "{err}");
    c.scope.project_ids = vec![8];
    let err = oberon::checkout::run(&gl, &c, &Git::HTTPS, tmp.path(), &tmp.path().join(".stage"), &req)
        .await
        .unwrap_err();
    assert!(err.contains("not in the gitlab scope"), "{err}");
    assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 0, "nothing created");
}

/// clone 的專案參照：路徑以 GitLab 回應的路徑再比對、只限 gitlab.mr 範圍、repo 網址必須在設定的 GitLab 之下；
/// 失敗時不建立任何目錄
#[tokio::test]
async fn clone_resolves_only_in_scope_projects() {
    let s = MockServer::start().await;
    let project = |id: u64, p: &str, url: String| json!({"id": id, "path_with_namespace": p, "http_url_to_repo": url, "default_branch": "main"});
    for (id, p) in [(7u64, "g/p"), (8, "g/q")] {
        let body = project(id, p, format!("{}/{p}.git", s.uri()));
        Mock::given(method("GET"))
            .and(path(format!("/api/v4/projects/{id}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(body.clone()))
            .mount(&s)
            .await;
        Mock::given(method("GET"))
            .and(path(format!("/api/v4/projects/{}", p.replace('/', "%2F"))))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(&s)
            .await;
    }
    // 路徑查詢回傳了不同的專案 (例如改名後的舊路徑)：拒絕
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/g%2Fold"))
        .respond_with(ResponseTemplate::new(200).set_body_json(project(7, "g/p", format!("{}/g/p.git", s.uri()))))
        .mount(&s)
        .await;
    // repo 網址在其他 host
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/9"))
        .respond_with(ResponseTemplate::new(200).set_body_json(project(
            9,
            "g/evil",
            "https://evil.example/g/evil.git".into(),
        )))
        .mount(&s)
        .await;
    let gl = GitLab::new_insecure_for_tests(&s.uri(), TOKEN).unwrap();
    let mut c = cfg(&s.uri());
    c.scope.project_ids = vec![7, 9];
    for ok in ["7", "g/p"] {
        let p = oberon::checkout::resolve_project(&gl, &c, ok).await.unwrap();
        assert_eq!(p.id, 7, "{ok}");
    }
    for (bad, why) in [
        ("g/old", "not found"),
        ("8", "not in the gitlab scope"),
        ("g/q", "not in the gitlab scope"),
        ("9", "not under the configured GitLab"),
        ("0", "invalid project"),
        ("../g/p", "numeric id or a group/project"),
        ("g/../p", "numeric id or a group/project"),
        ("g/.p", "numeric id or a group/project"),
        ("g%2Fp", "numeric id or a group/project"),
        ("p", "numeric id or a group/project"),
        ("123456789012345678901", "numeric id or a group/project"),
    ] {
        let err = oberon::checkout::resolve_project(&gl, &c, bad).await.unwrap_err();
        assert!(err.contains(why), "{bad}: {err}");
    }
    // clone 也以 slot、agent 與範圍檢查，不建目錄
    let tmp = tempfile::tempdir().unwrap();
    let stage = tmp.path().join(".stage");
    for (agent, project, why) in [
        ("main", 8, "not in the gitlab scope"),
        ("main", 9, "not under the configured GitLab"),
        ("../x", 7, "invalid clone target"),
    ] {
        let t = oberon::checkout::CloneRequest {
            agent,
            project,
            slot: oberon::checkout::Slot {
                dir: "gitlab/g/p/1",
                base: None,
            },
        };
        let err = oberon::checkout::clone_project(&gl, &c, &Git::HTTPS, tmp.path(), &stage, &t)
            .await
            .unwrap_err();
        assert!(err.contains(why), "{agent} {project}: {err}");
    }
    assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 0, "nothing created");
}

async fn call(w: &mut (impl AsyncWriteExt + Unpin), r: &mut (impl AsyncBufReadExt + Unpin), line: &str) -> Value {
    w.write_all(line.as_bytes()).await.unwrap();
    w.write_all(b"\n").await.unwrap();
    let mut buf = String::new();
    tokio::time::timeout(Duration::from_secs(5), r.read_line(&mut buf))
        .await
        .unwrap()
        .unwrap();
    serde_json::from_str(&buf).unwrap()
}

#[tokio::test]
async fn control_channel_init_comment_and_events() {
    let s = server().await;
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/7"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": 7, "http_url_to_repo": format!("{}/g/p.git", s.uri()), "default_branch": "main",
            "path_with_namespace": "g/p"
        })))
        .mount(&s)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/8"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": 8, "http_url_to_repo": format!("{}/o/q.git", s.uri()), "default_branch": "main",
            "path_with_namespace": "o/q"
        })))
        .mount(&s)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/v4/projects/7/merge_requests/3/notes"))
        .and(header("PRIVATE-TOKEN", TOKEN))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({"id": 42})))
        .expect(1)
        .mount(&s)
        .await;
    let tmp = tempfile::tempdir().unwrap();
    let link = Link::new(tmp.path().to_path_buf(), tmp.path().join(".stage"), Git::HTTPS, true);
    let (ours, theirs) = tokio::io::duplex(1 << 20);
    let (r, w) = tokio::io::split(theirs);
    let l2 = link.clone();
    tokio::spawn(async move { l2.attach(r, w).await });
    let (cr, mut cw) = tokio::io::split(ours);
    let mut cr = BufReader::new(cr);

    // 未初始化
    let v = call(
        &mut cw,
        &mut cr,
        r#"{"id":1,"op":"comment","args":{"kind":"mr","project_id":7,"iid":3,"body":"x"}}"#,
    )
    .await;
    assert_eq!((v["id"].as_u64(), v["ok"].as_bool()), (Some(1), Some(false)));
    // 不合法的 init (網址含路徑) 拒絕
    let bad = json!({"id": 2, "op": "init", "args": cfg("https://gitlab.example.com/x").token_json()});
    let v = call(&mut cw, &mut cr, &bad.to_string()).await;
    assert_eq!(v["ok"], false);
    let init = json!({"id": 3, "op": "init", "args": cfg(&s.uri()).token_json()});
    let v = call(&mut cw, &mut cr, &init.to_string()).await;
    assert_eq!(v["ok"], true, "{v}");
    for bad in [
        r#"{"id":4,"op":"comment","args":{"kind":"mr","project_id":8,"iid":3,"body":"x"}}"#,
        r#"{"id":4,"op":"comment","args":{"kind":"commit","project_id":7,"iid":3,"body":"x"}}"#,
        r#"{"id":4,"op":"comment","args":{"kind":"mr","project_id":7,"iid":3,"body":""}}"#,
        r#"{"id":4,"op":"comment","args":{"kind":"mr","project_id":7,"iid":3,"body":"x","internal":false}}"#,
        r#"{"id":4,"op":"checkout","args":{"agent":"../x","kind":"mr","project_id":7,"iid":3}}"#,
        r#"{"id":4,"op":"delete_project","args":{}}"#,
        r#"{"id":4,"op":"init","args":{},"extra":1}"#,
        // 範圍外的操作與不合法的參數
        r#"{"id":4,"op":"comment","args":{"kind":"issue","project_id":7,"iid":3,"body":"x","position":{"path":"a","line":1,"side":"new"}}}"#,
        r#"{"id":4,"op":"comment","args":{"kind":"mr","project_id":7,"iid":3,"body":"x","position":{"path":"../etc/passwd","line":1,"side":"new"}}}"#,
        r#"{"id":4,"op":"comment","args":{"kind":"mr","project_id":7,"iid":3,"body":"x","position":{"path":"a","line":0,"side":"new"}}}"#,
        r#"{"id":4,"op":"review","args":{"project_id":7,"iid":3,"action":"approve"}}"#,
        r#"{"id":4,"op":"issue_update","args":{"project_id":7,"iid":3,"add_labels":["a,b"],"remove_labels":[]}}"#,
        r#"{"id":4,"op":"issue_update","args":{"project_id":7,"iid":3,"add_labels":[],"remove_labels":[],"state":"delete"}}"#,
        r#"{"id":4,"op":"push","args":{"agent":"main","kind":"mr","project_id":7,"repo":"../x","branch":"uran/x","secret_digests":[],"allow_ci":false}}"#,
        r#"{"id":4,"op":"push","args":{"agent":"main","kind":"mr","project_id":7,"repo":"r","branch":"uran/x","secret_digests":[],"allow_ci":false,"expect_head":"HEAD"}}"#,
        r#"{"id":4,"op":"create_mr","args":{"kind":"mr","project_id":7,"branch":"main","title":"t","description":"d"}}"#,
    ] {
        let v = call(&mut cw, &mut cr, bad).await;
        assert_eq!((v["id"].as_u64(), v["ok"].as_bool()), (Some(4), Some(false)), "{bad}");
    }
    let v = call(
        &mut cw,
        &mut cr,
        r#"{"id":5,"op":"comment","args":{"kind":"mr","project_id":7,"iid":3,"body":"LGTM"}}"#,
    )
    .await;
    assert_eq!(v["result"]["note_id"], 42, "{v}");

    // 事件：core 確認才算交付
    let l3 = link.clone();
    let task = poll::new_task(
        &serde_json::from_value(todo(1, 10, "alice", "MergeRequest", "mentioned")).unwrap(),
        Kind::Mr,
        &poll::Target {
            creator: "alice".into(),
            changes: Some("3".into()),
            sha: None,
        },
        &cfg(&s.uri()),
    );
    let t2 = task.clone();
    let sent = tokio::spawn(async move { l3.send_task(&task).await });
    let mut buf = String::new();
    cr.read_line(&mut buf).await.unwrap();
    let ev: Value = serde_json::from_str(&buf).unwrap();
    assert_eq!(ev["event"], "new_task");
    assert!(!buf.contains(TOKEN));
    cw.write_all(format!("{{\"ack\":{},\"ok\":true}}\n", ev["seq"]).as_bytes())
        .await
        .unwrap();
    let a = sent.await.unwrap().unwrap();
    assert_eq!((a.state.as_str(), a.reply), ("queued", None), "default state");
    // core 指定狀態與通知；拒絕時不算交付；未知欄位 (core 不會送) 拒絕整行
    for (ack, want) in [
        (
            r#""ok":true,"state":"skipped","reply":"too big""#,
            Some(("skipped", Some("too big"))),
        ),
        (r#""ok":false"#, None),
    ] {
        let l4 = link.clone();
        let t = t2.clone();
        let sent = tokio::spawn(async move { l4.send_task(&t).await });
        let mut buf = String::new();
        cr.read_line(&mut buf).await.unwrap();
        let ev: Value = serde_json::from_str(&buf).unwrap();
        cw.write_all(format!("{{\"ack\":{},{ack}}}\n", ev["seq"]).as_bytes())
            .await
            .unwrap();
        let got = sent.await.unwrap();
        assert_eq!(
            got.as_ref().map(|a| (a.state.as_str(), a.reply.as_deref())),
            want,
            "{ack}"
        );
    }

    // 超過上限的行：中斷連線，設定 (token) 一併清除
    cw.write_all(&vec![b'a'; oberon::MAX_LINE + 1]).await.unwrap();
    cw.write_all(b"\n").await.unwrap();
    for _ in 0..100 {
        if !link.connected().await {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(!link.connected().await);
    assert!(link.ready().await.is_none());
}

/// 關閉的能力：oberon 也拒絕 (core 被繞過、或兩邊設定不同步時仍 fail closed)，不呼叫 GitLab
#[tokio::test]
async fn disabled_switches_are_refused_by_oberon() {
    let s = server().await;
    let tmp = tempfile::tempdir().unwrap();
    let link = Link::new(tmp.path().to_path_buf(), tmp.path().join(".stage"), Git::HTTPS, true);
    let (ours, theirs) = tokio::io::duplex(1 << 20);
    let (r, w) = tokio::io::split(theirs);
    let l2 = link.clone();
    tokio::spawn(async move { l2.attach(r, w).await });
    let (cr, mut cw) = tokio::io::split(ours);
    let mut cr = BufReader::new(cr);
    let mut c = cfg(&s.uri());
    c.allow = oberon::config::Allow::default();
    let init = json!({"id": 1, "op": "init", "args": c.token_json()});
    assert_eq!(call(&mut cw, &mut cr, &init.to_string()).await["ok"], true);
    let digests: Vec<Value> = vec![];
    for (id, op, args, switch) in [
        (
            2,
            "checkout",
            json!({"agent": "main", "kind": "mr", "project_id": 7, "iid": 3}),
            "review_mr",
        ),
        (
            3,
            "checkout",
            json!({"agent": "main", "kind": "issue", "project_id": 7, "iid": 3}),
            "process_issue",
        ),
        (
            4,
            "fetch_discussion",
            json!({"agent": "main", "kind": "mr", "project_id": 7, "iid": 3}),
            "review_mr",
        ),
        (5, "resolve_project", json!({"project": "g/p"}), "clone"),
        (
            50,
            "resolve_project",
            json!({"project": "g/p", "purpose": "link"}),
            "push",
        ),
        (
            6,
            "clone",
            json!({"agent": "main", "project_id": 7, "slot": {"dir": "gitlab/g/p/1"}}),
            "clone",
        ),
        (
            7,
            "comment",
            json!({"kind": "mr", "project_id": 7, "iid": 3, "body": "x"}),
            "comment",
        ),
        (
            8,
            "review",
            json!({"project_id": 7, "iid": 3, "action": "approve", "expect_sha": "a".repeat(40)}),
            "approve",
        ),
        (9, "mr_head", json!({"project_id": 7, "iid": 3}), "approve"),
        (
            10,
            "issue_update",
            json!({"project_id": 7, "iid": 3, "add_labels": [], "remove_labels": []}),
            "issue_update",
        ),
        (
            11,
            "push",
            json!({"agent": "main", "project_id": 7, "repo": "r", "branch": "uran/x",
                           "secret_digests": digests, "allow_ci": false}),
            "push",
        ),
        (
            12,
            "create_mr",
            json!({"project_id": 7, "branch": "uran/x", "title": "t", "description": "d"}),
            "create_mr",
        ),
    ] {
        let v = call(&mut cw, &mut cr, &json!({"id": id, "op": op, "args": args}).to_string()).await;
        assert_eq!(v["ok"], false, "{op}");
        let err = v["error"].as_str().unwrap();
        assert!(err.contains(&format!("gitlab.allow.{switch} is off")), "{op}: {err}");
    }
    // init 以外沒有呼叫 GitLab (只有 /user)
    let reqs = s.received_requests().await.unwrap();
    assert!(
        reqs.iter().all(|r| r.url.path() == "/api/v4/user"),
        "{:?}",
        reqs.iter().map(|r| r.url.path().to_string()).collect::<Vec<_>>()
    );
}

/// 回覆在觸發的 thread：internal 的 thread 直接回覆；設定為 internal 但 thread 是公開的，改發新的 internal note
/// (GitLab 的回覆沿用 thread 的可見度)；找不到的留言、同時指定位置都拒絕
#[tokio::test]
async fn comments_reply_in_the_thread_without_widening_visibility() {
    let s = server().await;
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/7"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": 7, "http_url_to_repo": format!("{}/g/p.git", s.uri()), "default_branch": "main",
            "path_with_namespace": "g/p"
        })))
        .mount(&s)
        .await;
    let n = |id: u64, internal: bool| {
        json!({"id": id, "body": "@uran-bot hi", "author": {"id": 10, "username": "alice"},
        "created_at": "2026-11-02T00:00:00Z", "system": false, "internal": internal})
    };
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/7/merge_requests/3/discussions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"id": "aaa111", "notes": [n(5, true)]},
            {"id": "bbb222", "notes": [n(6, false), n(7, true)]}
        ])))
        .mount(&s)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/v4/projects/7/merge_requests/3/discussions/aaa111/notes"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({"id": 50})))
        .expect(1)
        .mount(&s)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/v4/projects/7/merge_requests/3/discussions/bbb222/notes"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({"id": 51})))
        .expect(0)
        .mount(&s)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/v4/projects/7/merge_requests/3/notes"))
        .and(body_json(json!({"body": "x", "internal": true})))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({"id": 52})))
        .expect(1)
        .mount(&s)
        .await;
    let tmp = tempfile::tempdir().unwrap();
    let link = Link::new(tmp.path().to_path_buf(), tmp.path().join(".stage"), Git::HTTPS, true);
    let (ours, theirs) = tokio::io::duplex(1 << 20);
    let (r, w) = tokio::io::split(theirs);
    let l2 = link.clone();
    tokio::spawn(async move { l2.attach(r, w).await });
    let (cr, mut cw) = tokio::io::split(ours);
    let mut cr = BufReader::new(cr);
    let init = json!({"id": 1, "op": "init", "args": cfg(&s.uri()).token_json()});
    assert_eq!(call(&mut cw, &mut cr, &init.to_string()).await["ok"], true);
    let comment = |id: u64, extra: Value| {
        let mut args = json!({"kind": "mr", "project_id": 7, "iid": 3, "body": "x"});
        for (k, v) in extra.as_object().unwrap() {
            args[k] = v.clone();
        }
        json!({"id": id, "op": "comment", "args": args}).to_string()
    };
    // internal 的 thread：回覆在 thread
    let v = call(&mut cw, &mut cr, &comment(2, json!({"reply_to": 5}))).await;
    assert_eq!(v["result"]["note_id"], 50, "{v}");
    // 公開的 thread (即使觸發的那則回覆是 internal)：改發新的 internal note
    let v = call(&mut cw, &mut cr, &comment(3, json!({"reply_to": 7}))).await;
    assert_eq!(v["result"]["note_id"], 52, "{v}");
    for (id, bad, why) in [
        (4, json!({"reply_to": 99}), "not found"),
        (
            5,
            json!({"reply_to": 5, "position": {"path": "a", "line": 1, "side": "new"}}),
            "cannot be combined",
        ),
        (6, json!({"reply_to": "5"}), "invalid arguments"),
    ] {
        let v = call(&mut cw, &mut cr, &comment(id, bad)).await;
        assert!(v["error"].as_str().unwrap().contains(why), "{v}");
    }
}

/// 公開留言 (`comment_visibility = "public"`) 時的新 thread 與行上留言：觸發的留言在 internal 的 thread
/// (或查不到) 時一律 internal，不因為改發新的 thread 而公開 internal 對話的內容
#[tokio::test]
async fn new_threads_stay_internal_when_the_trigger_thread_is_internal() {
    let s = server().await;
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/7"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": 7, "http_url_to_repo": format!("{}/g/p.git", s.uri()), "default_branch": "main",
            "path_with_namespace": "g/p"
        })))
        .mount(&s)
        .await;
    let n = |id: u64, internal: bool| {
        json!({"id": id, "body": "@uran-bot hi", "author": {"id": 10, "username": "alice"},
        "created_at": "2026-11-02T00:00:00Z", "system": false, "internal": internal})
    };
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/7/merge_requests/3/discussions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"id": "aaa111", "notes": [n(5, true)]},
            {"id": "bbb222", "notes": [n(6, false)]}
        ])))
        .mount(&s)
        .await;
    for (body, internal) in [
        ("internal-thread", true),
        ("missing", true),
        ("public-thread", false),
        ("no-context", false),
    ] {
        Mock::given(method("POST"))
            .and(path("/api/v4/projects/7/merge_requests/3/notes"))
            .and(body_json(json!({"body": body, "internal": internal})))
            .respond_with(ResponseTemplate::new(201).set_body_json(json!({"id": 60})))
            .expect(1)
            .mount(&s)
            .await;
    }
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/7/merge_requests/3"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "iid": 3, "title": "t", "state": "opened", "description": "", "author": {"id": 10, "username": "alice"},
            "sha": "a".repeat(40), "source_branch": "f", "target_branch": "main",
            "diff_refs": {"base_sha": "b".repeat(40), "head_sha": "a".repeat(40), "start_sha": "b".repeat(40)}
        })))
        .with_priority(1)
        .mount(&s)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/v4/projects/7/merge_requests/3/discussions"))
        .and(wiremock::matchers::body_partial_json(
            json!({"body": "line", "internal": true}),
        ))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({"notes": [{"id": 61}]})))
        .expect(1)
        .mount(&s)
        .await;
    let mut c = cfg(&s.uri());
    c.internal_notes = false;
    let tmp = tempfile::tempdir().unwrap();
    let link = Link::new(tmp.path().to_path_buf(), tmp.path().join(".stage"), Git::HTTPS, true);
    let (ours, theirs) = tokio::io::duplex(1 << 20);
    let (r, w) = tokio::io::split(theirs);
    let l2 = link.clone();
    tokio::spawn(async move { l2.attach(r, w).await });
    let (cr, mut cw) = tokio::io::split(ours);
    let mut cr = BufReader::new(cr);
    let init = json!({"id": 1, "op": "init", "args": c.token_json()});
    assert_eq!(call(&mut cw, &mut cr, &init.to_string()).await["ok"], true);
    let comment = |id: u64, body: &str, extra: Value| {
        let mut args = json!({"kind": "mr", "project_id": 7, "iid": 3, "body": body});
        for (k, v) in extra.as_object().unwrap() {
            args[k] = v.clone();
        }
        json!({"id": id, "op": "comment", "args": args}).to_string()
    };
    for (id, body, extra) in [
        (2, "internal-thread", json!({"context_note": 5})),
        (3, "missing", json!({"context_note": 99})),
        (4, "public-thread", json!({"context_note": 6})),
        (5, "no-context", json!({})),
        (
            6,
            "line",
            json!({"context_note": 5, "position": {"path": "a.rs", "line": 1, "side": "new"}}),
        ),
    ] {
        let v = call(&mut cw, &mut cr, &comment(id, body, extra)).await;
        assert!(v["result"]["note_id"].is_u64(), "{body}: {v}");
    }
    assert!(
        call(&mut cw, &mut cr, &comment(7, "x", json!({"context_note": "5"}))).await["error"]
            .as_str()
            .unwrap()
            .contains("invalid arguments")
    );
}

#[tokio::test]
async fn second_control_connection_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let link = Link::new(tmp.path().to_path_buf(), tmp.path().join(".stage"), Git::HTTPS, true);
    let (_a, b) = tokio::io::duplex(1024);
    let (r, w) = tokio::io::split(b);
    let l2 = link.clone();
    tokio::spawn(async move { l2.attach(r, w).await });
    for _ in 0..100 {
        if link.connected().await {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let (_c, d) = tokio::io::duplex(1024);
    let (r, w) = tokio::io::split(d);
    assert!(!link.attach(r, w).await);
}

trait TokenJson {
    fn token_json(&self) -> Value;
}

impl TokenJson for Init {
    fn token_json(&self) -> Value {
        let a = &self.allow;
        let kind = |k: &oberon::config::KindConfig| json!({"allow_untrusted_creators": k.allow_untrusted_creators, "label": k.label, "trusted_users": k.trusted_users});
        json!({
            "url": self.url, "token": self.token, "trusted_users": self.trusted_users,
            "bot_username": self.bot_username, "branch_prefix": self.branch_prefix,
            "scope": {"project_ids": self.scope.project_ids, "project_paths": self.scope.project_paths,
                      "groups": self.scope.groups},
            "allow": {"review_mr": a.review_mr, "process_issue": a.process_issue, "comment": a.comment,
                      "issue_update": a.issue_update, "clone": a.clone, "push": a.push,
                      "create_mr": a.create_mr, "approve": a.approve, "mr_update": a.mr_update},
            "mr": kind(&self.mr), "issue": kind(&self.issue), "keep_repo_claude": self.keep_repo_claude,
            "poll_secs": self.poll_secs,
            "since": self.since, "internal_notes": self.internal_notes
        })
    }
}

/// label 觸發：範圍內帶 `ai-review` 的 MR，由 trusted、Developer 以上的人加上 label 才成為任務；
/// 草稿、skip-ai、範圍外、不可信或權限不足的人加的、太大的、bot 自己加的、早於 since 的都略過並說明原因；
/// MR 的 commit 穩定 10 分鐘後才審，同一個 commit 只審一次，新的 commit 再審一次
#[tokio::test]
async fn label_triggered_merge_requests() {
    let s = MockServer::start().await;
    let sha = |c: char| c.to_string().repeat(40);
    let mr = |iid: u64, project: u64, extra: Value| {
        let mut v = json!({"iid": iid, "project_id": project, "title": format!("MR {iid}"),
            "author": {"id": 10, "username": "alice"}, "labels": ["ai-review"], "draft": false,
            "sha": sha('a'), "web_url": format!("{}/team/app/-/merge_requests/{iid}", s.uri())});
        for (k, x) in extra.as_object().unwrap() {
            v[k] = x.clone();
        }
        v
    };
    let list = json!([
        mr(3, 7, json!({})),
        mr(4, 7, json!({"draft": true})),
        mr(5, 7, json!({"labels": ["ai-review", "Skip-AI"]})),
        mr(6, 7, json!({})),
        mr(7, 7, json!({})),
        mr(8, 7, json!({})),
        mr(9, 99, json!({})),
        mr(10, 7, json!({})),
        mr(11, 7, json!({})),
        mr(12, 7, json!({"labels": ["other"]})),
    ]);
    Mock::given(method("GET"))
        .and(path("/api/v4/groups/team/merge_requests"))
        .and(query_param("state", "opened"))
        .and(query_param("labels", "ai-review"))
        .respond_with(ResponseTemplate::new(200).set_body_json(list))
        .mount(&s)
        .await;
    for (id, p) in [(7, "team/app"), (99, "other/x")] {
        Mock::given(method("GET"))
            .and(path(format!("/api/v4/projects/{id}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": id, "path_with_namespace": p, "http_url_to_repo": format!("{}/{p}.git", s.uri())
            })))
            .mount(&s)
            .await;
    }
    let ev = |id: u64, who: &str, uid: u64, action: &str, label: &str, at: &str| json!({"id": id, "user": {"id": uid, "username": who}, "label": {"name": label}, "action": action, "created_at": at});
    let t = "2026-11-02T00:00:00Z";
    let events = [
        (
            3,
            json!([
                ev(30, "mallory", 12, "add", "ai-review", t),
                ev(31, "alice", 10, "add", "AI-Review", t),
                ev(32, "x", 1, "remove", "other", t)
            ]),
        ),
        (6, json!([ev(60, "mallory", 12, "add", "ai-review", t)])),
        (7, json!([ev(70, "bob", 11, "add", "ai-review", t)])),
        (8, json!([ev(80, "alice", 10, "add", "ai-review", t)])),
        (10, json!([ev(100, "uran-bot", 99, "add", "ai-review", t)])),
        (
            11,
            json!([ev(110, "alice", 10, "add", "ai-review", "2026-10-31T23:59:59Z")]),
        ),
    ];
    for (iid, e) in events {
        Mock::given(method("GET"))
            .and(path(format!(
                "/api/v4/projects/7/merge_requests/{iid}/resource_label_events"
            )))
            .respond_with(ResponseTemplate::new(200).set_body_json(e))
            .mount(&s)
            .await;
    }
    for (uid, level) in [(10, 30), (11, 20)] {
        Mock::given(method("GET"))
            .and(path(format!("/api/v4/projects/7/members/all/{uid}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"access_level": level, "state": "active"})))
            .mount(&s)
            .await;
    }
    for (iid, count) in [(3, "12"), (8, "1000+")] {
        Mock::given(method("GET"))
            .and(path(format!("/api/v4/projects/7/merge_requests/{iid}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "iid": iid, "title": "t", "state": "opened", "author": {"id": 10, "username": "alice"},
                "sha": sha('a'), "source_branch": "f", "target_branch": "main", "changes_count": count
            })))
            .mount(&s)
            .await;
    }
    let mut c = cfg(&s.uri());
    c.scope.groups = vec!["team".into()];
    c.scope.project_ids = vec![];
    c.mr.label = "ai-review".into();
    let gl = GitLab::new_insecure_for_tests(&s.uri(), TOKEN).unwrap();
    let mut mem = poll::Memory::default();
    let t0 = 1_800_000_000_000;
    // 第一次看到這個 commit：等待穩定，不交出 (略過原因仍回報)
    let (tasks, skipped) = poll::poll_labels(&gl, &c, &mut mem, t0).await.unwrap();
    assert!(tasks.is_empty());
    let mut reasons: Vec<(u64, poll::Reason)> = skipped.iter().map(|k| (k.iid, k.reason)).collect();
    reasons.sort_by_key(|r| r.0);
    assert_eq!(
        reasons,
        [
            (4, poll::Reason::Draft),
            (5, poll::Reason::Excluded),
            (9, poll::Reason::Scope)
        ],
        "before settling only the static reasons"
    );
    // 剛好差 1 毫秒還不到
    let (tasks, _) = poll::poll_labels(&gl, &c, &mut mem, t0 + poll::SETTLE_MS - 1)
        .await
        .unwrap();
    assert!(tasks.is_empty());
    let (tasks, skipped) = poll::poll_labels(&gl, &c, &mut mem, t0 + poll::SETTLE_MS)
        .await
        .unwrap();
    // MR 8 (1000+ 個檔案) 也交給 core：大小由 core 依設定判斷 (gitlab.mr.max_changed_files、large_mr)
    assert_eq!(tasks.len(), 2, "{}", tasks.len());
    let t8 = &tasks.iter().find(|t| t.task.iid == 8).unwrap().task;
    assert_eq!(
        (t8.changes.as_deref(), t8.mr_sha.as_deref()),
        (Some("1000+"), Some(sha('a').as_str()))
    );
    let keys: Vec<String> = tasks.iter().map(|t| t.key.clone()).collect();
    let tasks: Vec<_> = tasks.into_iter().filter(|t| t.task.iid == 3).collect();
    let t3 = &tasks[0].task;
    assert_eq!(t3.changes.as_deref(), Some("12"));
    assert_eq!(
        (t3.iid, t3.todo_id, t3.label_event, t3.author.as_str()),
        (3, 0, Some(31), "alice")
    );
    assert_eq!(t3.head_sha.as_deref(), Some(sha('a').as_str()));
    assert_eq!(t3.path, "team/app");
    let mut reasons: Vec<(u64, poll::Reason)> = skipped.iter().map(|k| (k.iid, k.reason)).collect();
    reasons.sort_by_key(|r| r.0);
    assert_eq!(
        reasons,
        [
            (6, poll::Reason::UntrustedTrigger),
            (7, poll::Reason::Role),
            (10, poll::Reason::UntrustedTrigger),
            (11, poll::Reason::BeforeSince),
        ]
    );
    // 交出後同一個 commit 不再交出、略過的原因不再重複回報
    for k in keys {
        mem.delivered(k, t0 + poll::SETTLE_MS);
    }
    let (tasks, skipped) = poll::poll_labels(&gl, &c, &mut mem, t0 + 2 * poll::SETTLE_MS)
        .await
        .unwrap();
    assert!(tasks.is_empty() && skipped.is_empty(), "{skipped:?}");
}

/// label 觸發的 Issue：機密的略過；同一次加 label 只產生一個任務；每小時上限
#[tokio::test]
async fn label_triggered_issues_and_rate_limit() {
    let s = MockServer::start().await;
    let issue = |iid: u64, confidential: bool| {
        json!({"iid": iid, "project_id": 7, "title": format!("Issue {iid}"), "author": {"id": 10, "username": "alice"},
               "labels": ["ai-task"], "confidential": confidential, "web_url": ""})
    };
    let mut list = vec![issue(1, true)];
    list.extend((2..=25).map(|i| issue(i, false)));
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/7/issues"))
        .and(query_param("labels", "ai-task"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!(list)))
        .mount(&s)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/7"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": 7, "path_with_namespace": "g/p", "http_url_to_repo": format!("{}/g/p.git", s.uri())
        })))
        .mount(&s)
        .await;
    for iid in 2..=25u64 {
        Mock::given(method("GET"))
            .and(path(format!("/api/v4/projects/7/issues/{iid}/resource_label_events")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                {"id": 1000 + iid, "user": {"id": 10, "username": "alice"}, "label": {"name": "ai-task"},
                 "action": "add", "created_at": "2026-11-02T00:00:00Z"}
            ])))
            .mount(&s)
            .await;
    }
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/7/members/all/10"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"access_level": 40})))
        .mount(&s)
        .await;
    let mut c = cfg(&s.uri());
    c.issue.label = "ai-task".into();
    let gl = GitLab::new_insecure_for_tests(&s.uri(), TOKEN).unwrap();
    let mut mem = poll::Memory::default();
    let now = 1_800_000_000_000;
    let (tasks, skipped) = poll::poll_labels(&gl, &c, &mut mem, now).await.unwrap();
    // Issue 不需等待穩定；同一輪就受每小時上限限制：24 個中只交出 20 個，其餘回報 rate_limited
    assert_eq!(tasks.len(), poll::LABEL_TASKS_PER_HOUR);
    assert_eq!(skipped[0].reason, poll::Reason::Confidential);
    assert_eq!(
        skipped.iter().filter(|k| k.reason == poll::Reason::RateLimited).count(),
        4
    );
    assert_eq!(tasks[0].task.label_event, Some(1002));
    assert_eq!(tasks[0].task.head_sha, None);
    for t in tasks {
        mem.delivered(t.key, now);
    }
    let (tasks, skipped) = poll::poll_labels(&gl, &c, &mut mem, now + 1).await.unwrap();
    assert!(tasks.is_empty());
    assert!(skipped.is_empty(), "rate_limited is reported once");
    // 一小時後恢復
    let (tasks, _) = poll::poll_labels(&gl, &c, &mut mem, now + 60 * 60 * 1000)
        .await
        .unwrap();
    assert_eq!(tasks.len(), 4);
}

/// 狀態 label：只換成指定的狀態並移除其他狀態；未開啟 state_labels 時不呼叫 GitLab；範圍外與未知狀態拒絕
#[tokio::test]
async fn state_labels_replace_each_other() {
    let s = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/7"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": 7, "path_with_namespace": "g/p", "http_url_to_repo": format!("{}/g/p.git", s.uri())
        })))
        .mount(&s)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/8"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": 8, "path_with_namespace": "o/q", "http_url_to_repo": format!("{}/o/q.git", s.uri())
        })))
        .mount(&s)
        .await;
    Mock::given(method("PUT"))
        .and(path("/api/v4/projects/7/merge_requests/3"))
        .and(body_json(json!({
            "add_labels": "agent::working",
            "remove_labels": "agent::queued,agent::awaiting-approval,agent::reviewing,agent::done,agent::needs-human,agent::cancelled,agent::declined,agent::expired,agent::skipped"
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .expect(1)
        .mount(&s)
        .await;
    let gl = GitLab::new_insecure_for_tests(&s.uri(), TOKEN).unwrap();
    let mut c = cfg(&s.uri());
    let off = oberon::control::Ready { cfg: c.clone(), gl };
    // 未開啟：不呼叫 (PUT 的 expect(1) 只算下面那一次)
    oberon::control::set_state(&off, "mr", 7, 3, "working").await.unwrap();
    c.state_labels = true;
    let on = oberon::control::Ready {
        cfg: c,
        gl: GitLab::new_insecure_for_tests(&s.uri(), TOKEN).unwrap(),
    };
    oberon::control::set_state(&on, "mr", 7, 3, "working").await.unwrap();
    for (kind, project, iid, state) in [
        ("mr", 8, 3, "working"),
        ("mr", 7, 3, "merged"),
        ("mr", 7, 3, "agent::done"),
        ("commit", 7, 3, "done"),
        ("mr", 7, 0, "done"),
    ] {
        assert!(
            oberon::control::set_state(&on, kind, project, iid, state)
                .await
                .is_err(),
            "{kind} {project} {iid} {state}"
        );
    }
}

/// 固定通知重送時不重複留言：bot 已經發過同樣內容就略過 (core 沒收到上次的回覆時會重送)
#[tokio::test]
async fn repeated_notices_are_posted_once() {
    let s = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/7"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": 7, "path_with_namespace": "g/p", "http_url_to_repo": format!("{}/g/p.git", s.uri())
        })))
        .mount(&s)
        .await;
    let note = |id: u64, who: &str, body: &str| {
        json!({"id": id, "body": body, "author": {"id": 1, "username": who},
               "created_at": "2026-11-02T00:00:00Z", "system": false, "internal": true})
    };
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/7/merge_requests/3/notes"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            note(5, "uran-bot", "already sent\n"),
            note(6, "alice", "not yet sent"),
        ])))
        .mount(&s)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/v4/projects/7/merge_requests/3/notes"))
        .and(body_json(json!({"body": "not yet sent", "internal": true})))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({"id": 9})))
        .expect(1)
        .mount(&s)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/v4/projects/7/merge_requests/3/notes"))
        .and(body_json(json!({"body": "already sent", "internal": true})))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({"id": 10})))
        .expect(0)
        .mount(&s)
        .await;
    let r = oberon::control::Ready {
        cfg: cfg(&s.uri()),
        gl: GitLab::new_insecure_for_tests(&s.uri(), TOKEN).unwrap(),
    };
    for body in ["already sent", "not yet sent"] {
        oberon::control::notify(&r, "mr", 7, 3, "declined", Some(body), None)
            .await
            .unwrap();
    }
}

/// mr_update：只能指定信任名單內的人或 bot；保留其他既有的 reviewer；開關關閉、範圍外、未知欄位拒絕
#[tokio::test]
async fn mr_reviewers_are_limited_to_trusted_users_and_the_bot() {
    let s = server().await;
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/7"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": 7, "path_with_namespace": "g/p", "http_url_to_repo": format!("{}/g/p.git", s.uri())
        })))
        .mount(&s)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/7/merge_requests/3"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "iid": 3, "title": "t", "state": "opened", "author": {"id": 10, "username": "alice"},
            "sha": "a".repeat(40), "source_branch": "f", "target_branch": "main",
            "reviewers": [{"id": 11, "username": "bob"}, {"id": 10, "username": "alice"}]
        })))
        .with_priority(1)
        .mount(&s)
        .await;
    for (name, id) in [("uran-bot", 99), ("alice", 10)] {
        Mock::given(method("GET"))
            .and(path("/api/v4/users"))
            .and(query_param("username", name))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([{"id": id, "username": name}])))
            .mount(&s)
            .await;
    }
    // bob (原本就在) 保留、alice 移除、bot 加入
    Mock::given(method("PUT"))
        .and(path("/api/v4/projects/7/merge_requests/3"))
        .and(body_json(json!({"reviewer_ids": [11, 99]})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .expect(1)
        .mount(&s)
        .await;
    let mut c = cfg(&s.uri());
    c.allow.mr_update = true;
    let tmp = tempfile::tempdir().unwrap();
    let link = Link::new(tmp.path().to_path_buf(), tmp.path().join(".stage"), Git::HTTPS, true);
    let (ours, theirs) = tokio::io::duplex(1 << 20);
    let (r, w) = tokio::io::split(theirs);
    let l2 = link.clone();
    tokio::spawn(async move { l2.attach(r, w).await });
    let (cr, mut cw) = tokio::io::split(ours);
    let mut cr = BufReader::new(cr);
    let init = json!({"id": 1, "op": "init", "args": c.token_json()});
    assert_eq!(call(&mut cw, &mut cr, &init.to_string()).await["ok"], true);
    let upd = |id: u64, args: Value| json!({"id": id, "op": "mr_update", "args": args}).to_string();
    let v = call(
        &mut cw,
        &mut cr,
        &upd(
            2,
            json!({"project_id": 7, "iid": 3, "add_reviewers": ["URAN-BOT"], "remove_reviewers": ["alice"]}),
        ),
    )
    .await;
    assert_eq!(v["result"]["reviewers"], 2, "{v}");
    let many: Vec<String> = (0..11).map(|_| "alice".to_string()).collect();
    for (id, bad, why) in [
        (
            3,
            json!({"project_id": 7, "iid": 3, "add_reviewers": ["mallory"]}),
            "not a trusted user",
        ),
        (
            4,
            json!({"project_id": 7, "iid": 3, "add_reviewers": ["a&b=1"]}),
            "not a trusted user",
        ),
        (5, json!({"project_id": 7, "iid": 3}), "invalid arguments"),
        (
            6,
            json!({"project_id": 7, "iid": 0, "add_reviewers": ["alice"]}),
            "invalid arguments",
        ),
        (
            7,
            json!({"project_id": 7, "iid": 3, "add_reviewers": many}),
            "invalid arguments",
        ),
        (
            8,
            json!({"project_id": 7, "iid": 3, "add_reviewers": ["alice"], "reviewer_ids": [1]}),
            "invalid arguments",
        ),
        (9, json!({"project_id": 8, "iid": 3, "add_reviewers": ["alice"]}), ""),
        (
            12,
            json!({"project_id": 7, "iid": 3, "remove_reviewers": ["a&b"]}),
            "invalid arguments",
        ),
    ] {
        let v = call(&mut cw, &mut cr, &upd(id, bad.clone())).await;
        assert!(v["error"].as_str().unwrap().contains(why), "{bad}: {v}");
    }
    // 開關關閉：拒絕
    c.allow.mr_update = false;
    let init = json!({"id": 10, "op": "init", "args": c.token_json()});
    assert_eq!(call(&mut cw, &mut cr, &init.to_string()).await["ok"], true);
    let v = call(
        &mut cw,
        &mut cr,
        &upd(11, json!({"project_id": 7, "iid": 3, "add_reviewers": ["alice"]})),
    )
    .await;
    assert!(v["error"].as_str().unwrap().contains("mr_update is off"), "{v}");
}

/// label 紀錄讀不完整 (被截在 500 筆) 時不處理：較新的事件 (例如不可信的人加的) 可能被截掉
#[tokio::test]
async fn truncated_label_events_fail_closed() {
    let s = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/7/merge_requests"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([{
            "iid": 3, "project_id": 7, "title": "x", "author": {"id": 10, "username": "alice"},
            "labels": ["ai-review"], "sha": "a".repeat(40)
        }])))
        .mount(&s)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/7"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": 7, "path_with_namespace": "g/p", "http_url_to_repo": format!("{}/g/p.git", s.uri())
        })))
        .mount(&s)
        .await;
    // 每一頁都滿 100 筆 (最早的是 alice 加的)：讀滿 5 頁後仍有更多
    let page: Vec<Value> = (0..100)
        .map(|i| {
            json!({"id": i + 1, "user": {"id": 10, "username": "alice"}, "label": {"name": "ai-review"},
                        "action": if i % 2 == 0 { "add" } else { "remove" }, "created_at": "2026-11-02T00:00:00Z"})
        })
        .collect();
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/7/merge_requests/3/resource_label_events"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!(page)))
        .mount(&s)
        .await;
    let mut c = cfg(&s.uri());
    c.mr.label = "ai-review".into();
    let gl = GitLab::new_insecure_for_tests(&s.uri(), TOKEN).unwrap();
    let mut mem = poll::Memory::default();
    let t0 = 1_800_000_000_000;
    poll::poll_labels(&gl, &c, &mut mem, t0).await.unwrap();
    let (tasks, skipped) = poll::poll_labels(&gl, &c, &mut mem, t0 + poll::SETTLE_MS)
        .await
        .unwrap();
    assert!(tasks.is_empty());
    assert_eq!(skipped[0].reason, poll::Reason::TooManyEvents);
}

/// 這個 label 最新的事件是移除 (之後又沒有人加)：不再觸發，即使之前是 trusted 的人加的
#[tokio::test]
async fn removed_label_no_longer_triggers() {
    let s = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/7/issues"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([{
            "iid": 4, "project_id": 7, "title": "x", "author": {"id": 10, "username": "alice"}, "labels": ["ai-task"]
        }])))
        .mount(&s)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/7"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": 7, "path_with_namespace": "g/p", "http_url_to_repo": format!("{}/g/p.git", s.uri())
        })))
        .mount(&s)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/7/issues/4/resource_label_events"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"id": 1, "user": {"id": 10, "username": "alice"}, "label": {"name": "ai-task"}, "action": "add", "created_at": "2026-11-02T00:00:00Z"},
            {"id": 2, "user": {"id": 10, "username": "alice"}, "label": {"name": "AI-task"}, "action": "remove", "created_at": "2026-11-02T00:00:01Z"}
        ])))
        .mount(&s)
        .await;
    let mut c = cfg(&s.uri());
    c.issue.label = "ai-task".into();
    let gl = GitLab::new_insecure_for_tests(&s.uri(), TOKEN).unwrap();
    let (tasks, skipped) = poll::poll_labels(&gl, &c, &mut poll::Memory::default(), 1_800_000_000_000)
        .await
        .unwrap();
    assert!(tasks.is_empty() && skipped.is_empty());
}
