//! 跨專案的 MR 清單 (`list_mrs` 沒有 `project`)：以 wiremock 模擬 GitLab。範圍、排除、筆數與分頁。

use oberon::config::Init;
use oberon::gitlab::GitLab;
use oberon::listing::{self, List};
use serde_json::{Value, json};
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

const HEAD: &str = "abcdef1111111111111111111111111111111111";

fn cfg(url: &str, scope: Value) -> Init {
    serde_json::from_value(json!({
        "url": url, "token": "glpat-list", "trusted_users": [], "bot_username": "uran-bot", "branch_prefix": "uran/",
        "scope": scope,
        "allow": {"review_mr": true, "process_issue": false, "comment": false, "issue_update": false,
                  "clone": false, "push": false, "create_mr": false, "approve": false},
        "mr": {"allow_untrusted_creators": false, "label": ""},
        "issue": {"allow_untrusted_creators": false, "label": ""},
        "keep_repo_claude": [], "poll_secs": 60, "since": "2026-11-01T00:00:00Z", "internal_notes": true
    }))
    .unwrap()
}

fn scope() -> Value {
    json!({"project_ids": [], "project_paths": ["solo/app"], "groups": ["example-group"],
           "exclude_project_ids": [9], "exclude_project_paths": ["example-group/hidden"],
           "exclude_groups": ["example-group/private"]})
}

fn mr(pid: u64, project: &str, iid: u64) -> Value {
    json!({"iid": iid, "project_id": pid, "title": format!("title of {project}"), "state": "opened", "draft": true,
           "sha": HEAD, "user_notes_count": 4, "author": {"username": "alice"}, "reviewers": [{"username": "bob"}],
           "source_branch": "fix", "target_branch": "main", "updated_at": "2026-12-01T00:00:00Z",
           "references": {"full": format!("{project}!{iid}")}})
}

async fn list(s: &MockServer, c: &Init, args: Value) -> Result<Value, String> {
    let gl = GitLab::new_insecure_for_tests(&s.uri(), "glpat-list").unwrap();
    listing::run(&gl, c, List::Mrs, &serde_json::from_value(args).unwrap()).await
}

fn keys(v: &Value) -> Vec<(String, u64)> {
    v["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| (i["path"].as_str().unwrap().to_string(), i["iid"].as_u64().unwrap()))
        .collect()
}

/// 只帶 reviewer：一次列出範圍內各專案的 MR；範圍外、排除 (不分大小寫) 與讀不到專案的只算筆數，不出現名稱與標題
#[tokio::test]
async fn reviewer_lists_every_project_in_scope() {
    let s = MockServer::start().await;
    let c = cfg(&s.uri(), scope());
    let mut no_ref = mr(5, "example-group/no-ref", 1);
    no_ref.as_object_mut().unwrap().remove("references");
    let mut forged = mr(6, "x", 1);
    forged["references"]["full"] = json!("example-group/../other/x!1");
    Mock::given(method("GET"))
        .and(path("/api/v4/merge_requests"))
        .and(query_param("scope", "all"))
        .and(query_param("state", "opened"))
        .and(query_param("reviewer_username", "bob"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            mr(1, "example-group/app", 3),
            mr(2, "example-group/sub/tool", 3),
            mr(3, "solo/app", 8),
            mr(4, "other/outside", 1),
            mr(4, "example-groupx/outside", 1),
            mr(9, "example-group/by-id", 1),
            mr(10, "Example-Group/Hidden", 1),
            mr(11, "example-group/PRIVATE/deep/app", 1),
            no_ref,
            forged,
        ])))
        .expect(1)
        .mount(&s)
        .await;
    let v = list(&s, &c, json!({"reviewer": "bob", "state": "opened"}))
        .await
        .unwrap();
    assert_eq!(
        keys(&v),
        [
            ("example-group/app".to_string(), 3),
            ("example-group/sub/tool".to_string(), 3),
            ("solo/app".to_string(), 8)
        ]
    );
    assert_eq!(
        (&v["filtered_out"], &v["next_page"], &v["truncated"]),
        (&json!(7), &Value::Null, &json!(false))
    );
    let i = &v["items"][0];
    for (k, want) in [
        ("project_id", json!(1)),
        ("title", json!("title of example-group/app")),
        ("author", json!("alice")),
        ("target_branch", json!("main")),
        ("sha", json!(HEAD)),
        ("user_notes_count", json!(4)),
        ("updated_at", json!("2026-12-01T00:00:00Z")),
        ("draft", json!(true)),
    ] {
        assert_eq!(i[k], want, "{k}");
    }
    let text = v.to_string().to_lowercase();
    for leak in ["other", "outside", "by-id", "hidden", "private", "no-ref"] {
        assert!(!text.contains(leak), "{leak}: {v}");
    }
}

/// 帶 search、labels 時不回傳濾掉的筆數：不能試出範圍外 MR 的內容與 label
#[tokio::test]
async fn search_does_not_reveal_filtered_matches() {
    let s = MockServer::start().await;
    let c = cfg(&s.uri(), scope());
    Mock::given(path("/api/v4/merge_requests"))
        .and(query_param("search", "launch"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([mr(4, "other/outside", 1)])))
        .mount(&s)
        .await;
    Mock::given(path("/api/v4/merge_requests"))
        .and(query_param("search", "nothing"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&s)
        .await;
    let hit = list(&s, &c, json!({"author": "alice", "search": "launch"}))
        .await
        .unwrap();
    let miss = list(&s, &c, json!({"author": "alice", "search": "nothing"}))
        .await
        .unwrap();
    assert_eq!(hit, miss);
    assert!(hit["filtered_out"].is_null());
    Mock::given(path("/api/v4/merge_requests"))
        .and(query_param("labels", "customer"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([mr(4, "other/outside", 1)])))
        .mount(&s)
        .await;
    let hit = list(&s, &c, json!({"author": "alice", "labels": ["customer"]}))
        .await
        .unwrap();
    assert_eq!(hit, miss);
}

/// 帶 group：查那個群組 (GitLab 含子群組)，篩選與排除照用；排除與範圍外的群組不呼叫 GitLab
#[tokio::test]
async fn group_includes_subgroups_and_keeps_exclusions() {
    let s = MockServer::start().await;
    let c = cfg(&s.uri(), scope());
    Mock::given(path("/api/v4/groups/example-group%2Fsub/merge_requests"))
        .and(query_param("labels", "bug"))
        .and(query_param("author_username", "alice"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            mr(2, "example-group/sub/tool", 3),
            mr(3, "example-group/sub/deep/lib", 4),
            mr(9, "example-group/sub/by-id", 1),
        ])))
        .expect(1)
        .mount(&s)
        .await;
    let v = list(
        &s,
        &c,
        json!({"group": "example-group/sub", "author": "alice", "labels": ["bug"]}),
    )
    .await
    .unwrap();
    assert_eq!(keys(&v).len(), 2, "{v}");
    assert!(v["filtered_out"].is_null());
    let n = s.received_requests().await.unwrap().len();
    for (g, why) in [
        ("example-group/Private", "excluded"),
        ("other", "not in the gitlab scope"),
        ("example-group/../other", "group path"),
        ("4", "not an id"),
    ] {
        let e = list(&s, &c, json!({"group": g})).await.unwrap_err();
        assert!(e.contains(why), "{g}: {e}");
    }
    assert_eq!(s.received_requests().await.unwrap().len(), n);
}

/// 範圍以專案 id 設定：查 id 的路徑後，只有包含範圍內專案的群組才查 MR；猜的群組 (存在與否) 與排除的專案的群組都一樣拒絕
#[tokio::test]
async fn groups_of_projects_set_by_id_are_resolved() {
    let s = MockServer::start().await;
    let c = cfg(
        &s.uri(),
        json!({"project_ids": [5, 7, 9], "project_paths": [], "groups": [], "exclude_project_ids": [9]}),
    );
    for (id, p) in [(7, "example-group/app"), (9, "secret-group/app")] {
        Mock::given(path(format!("/api/v4/projects/{id}")))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({"id": id, "path_with_namespace": p,
                "default_branch": "main", "http_url_to_repo": format!("{}/{p}.git", s.uri())})),
            )
            .mount(&s)
            .await;
    }
    Mock::given(path("/api/v4/groups/example-group/merge_requests"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!([mr(7, "example-group/app", 3), mr(8, "example-group/other", 1)])),
        )
        .expect(1)
        .mount(&s)
        .await;
    for g in ["secret-group", "real-but-outside", "no-such-group"] {
        let e = list(&s, &c, json!({"group": g})).await.unwrap_err();
        assert_eq!(e, format!("group {g} is not in the gitlab scope"));
    }
    let reqs = s.received_requests().await.unwrap();
    assert!(!reqs.iter().any(|r| r.url.path().contains("/groups/")));
    let v = list(&s, &c, json!({"group": "example-group"})).await.unwrap();
    assert_eq!(keys(&v), [("example-group/app".to_string(), 3)]);
    assert_eq!(v["filtered_out"], 1);
}

/// 分頁：52 + 範圍外 3 筆分兩頁，合起來不重複、不遺漏；到頁數上限時標示 truncated
#[tokio::test]
async fn pages_cover_everything_once() {
    let s = MockServer::start().await;
    let c = cfg(&s.uri(), scope());
    let mut all: Vec<Value> = (1..=52).map(|i| mr(1, "example-group/app", i)).collect();
    for at in [0, 20, 51] {
        all.insert(at, mr(4, "other/outside", 900));
    }
    for (page, part) in [("1", &all[..50]), ("2", &all[50..]), ("50", &all[..50])] {
        Mock::given(path("/api/v4/merge_requests"))
            .and(query_param("page", page))
            .and(query_param("per_page", "50"))
            .and(query_param("order_by", "created_at"))
            .and(query_param("sort", "desc"))
            .respond_with(ResponseTemplate::new(200).set_body_json(part))
            .mount(&s)
            .await;
    }
    let one = list(&s, &c, json!({"reviewer": "bob"})).await.unwrap();
    assert_eq!((&one["next_page"], &one["filtered_out"]), (&json!(2), &json!(2)));
    let two = list(&s, &c, json!({"reviewer": "bob", "page": 2})).await.unwrap();
    assert_eq!((&two["next_page"], &two["filtered_out"]), (&Value::Null, &json!(1)));
    let mut iids: Vec<u64> = keys(&one).into_iter().chain(keys(&two)).map(|(_, i)| i).collect();
    iids.sort_unstable();
    assert_eq!(iids, (1..=52).collect::<Vec<u64>>());
    let last = list(&s, &c, json!({"reviewer": "bob", "page": 50})).await.unwrap();
    assert_eq!((&last["next_page"], &last["truncated"]), (&Value::Null, &json!(true)));
}

/// 帶 project 的清單不變：路徑、排序與欄位
#[tokio::test]
async fn project_lists_are_unchanged() {
    let s = MockServer::start().await;
    let c = cfg(&s.uri(), scope());
    Mock::given(path("/api/v4/projects/1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"id": 1,
            "path_with_namespace": "example-group/app", "default_branch": "main",
            "http_url_to_repo": format!("{}/example-group/app.git", s.uri())})))
        .mount(&s)
        .await;
    Mock::given(path("/api/v4/projects/1/merge_requests"))
        .and(query_param("order_by", "updated_at"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([mr(1, "example-group/app", 3)])))
        .expect(1)
        .mount(&s)
        .await;
    let v = list(&s, &c, json!({"project": "1", "reviewer": "bob"})).await.unwrap();
    assert_eq!(
        v,
        json!({"project_id": 1, "path": "example-group/app", "page": 1, "next_page": null, "items": [{
            "iid": 3, "title": "title of example-group/app", "state": "opened", "draft": true, "author": "alice",
            "reviewers": ["bob"], "labels": [], "source_branch": "fix", "target_branch": "main",
            "updated_at": "2026-12-01T00:00:00Z", "web_url": ""}]})
    );
}
