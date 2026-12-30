//! WebUI 的 GitLab 頁 (`web_*`)：以 wiremock 模擬 GitLab。範圍、機密 Issue、HEAD 綁定、mergeable、
//! bot 的留言、不存在的 label、分支前綴、redirect 等繞過案例。

use oberon::config::Init;
use oberon::gitlab::GitLab;
use oberon::web::{self, WebUpdateArgs};
use serde_json::{Value, json};
use wiremock::matchers::{body_json, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

const TOKEN: &str = "glpat-web-secret";
const HEAD: &str = "abcdef1111111111111111111111111111111111";
const OTHER: &str = "2222222222222222222222222222222222222222";

fn cfg(url: &str) -> Init {
    serde_json::from_value(json!({
        "url": url, "token": TOKEN, "trusted_users": [], "bot_username": "uran-bot", "branch_prefix": "uran/",
        "scope": {"project_ids": [7], "project_paths": [], "groups": [], "exclude_project_ids": [9]},
        "allow": {"review_mr": false, "process_issue": false, "comment": false, "issue_update": false,
                  "clone": false, "push": false, "create_mr": false, "approve": false},
        "mr": {"allow_untrusted_creators": false, "label": ""},
        "issue": {"allow_untrusted_creators": false, "label": ""},
        "keep_repo_claude": [], "poll_secs": 60, "since": "2026-11-01T00:00:00Z", "internal_notes": true
    }))
    .unwrap()
}

async fn get(s: &MockServer, p: &str, body: Value) {
    Mock::given(method("GET"))
        .and(path(format!("/api/v4{p}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .mount(s)
        .await;
}

/// 不應該被呼叫的寫入
async fn never(s: &MockServer, m: &str, p: &str) {
    Mock::given(method(m))
        .and(path(format!("/api/v4{p}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .expect(0)
        .mount(s)
        .await;
}

async fn server() -> (MockServer, GitLab, Init) {
    let s = MockServer::start().await;
    for (id, p) in [(7u64, "g/p"), (8u64, "g/q"), (9u64, "g/p2")] {
        get(
            &s,
            &format!("/projects/{id}"),
            json!({"id": id, "path_with_namespace": p, "http_url_to_repo": format!("{}/{p}.git", s.uri()),
                   "default_branch": "main"}),
        )
        .await;
    }
    get(
        &s,
        "/projects/7/merge_requests/3",
        json!({"iid": 3, "title": "Fix", "state": "opened", "sha": HEAD, "detailed_merge_status": "mergeable",
               "updated_at": "2026-12-01T00:00:00Z", "author": {"username": "alice"},
               "reviewers": [{"id": 5, "username": "bob"}]}),
    )
    .await;
    get(
        &s,
        "/projects/7/merge_requests/4",
        json!({"iid": 4, "title": "WIP", "state": "opened", "sha": HEAD, "detailed_merge_status": "ci_still_running"}),
    )
    .await;
    get(
        &s,
        "/projects/7/issues/5",
        json!({"iid": 5, "title": "Bug", "state": "opened", "confidential": false,
                                          "updated_at": "2026-12-01T00:00:00Z"}),
    )
    .await;
    get(
        &s,
        "/projects/7/issues/6",
        json!({"iid": 6, "title": "Secret", "state": "opened", "confidential": true}),
    )
    .await;
    get(
        &s,
        "/projects/7/issues/10",
        json!({"iid": 10, "title": "No field", "state": "opened"}),
    )
    .await;
    let gl = GitLab::new_insecure_for_tests(&s.uri(), TOKEN).unwrap();
    let c = cfg(&s.uri());
    (s, gl, c)
}

async fn update(gl: &GitLab, c: &Init, v: Value) -> Result<Value, String> {
    web::update(gl, c, WebUpdateArgs::parse(v)?).await
}

fn mr(action: Value) -> Value {
    let mut v = json!({"kind": "mr", "project_id": 7, "iid": 3});
    v.as_object_mut().unwrap().extend(action.as_object().unwrap().clone());
    v
}

/// 範圍外、排除的專案與機密 (含沒有欄位) 的 Issue：讀寫都拒絕，不呼叫寫入
#[tokio::test]
async fn scope_and_confidential_are_enforced() {
    let (s, gl, c) = server().await;
    never(&s, "POST", "/projects/7/issues/6/notes").await;
    never(&s, "POST", "/projects/8/merge_requests/3/notes").await;
    let item =
        |kind: &str, pid: u64, iid: u64| json!({"kind": kind, "project_id": pid, "iid": iid, "section": "overview"});
    for (kind, pid, iid, why) in [
        ("mr", 8, 3, "not in the gitlab scope"),
        ("mr", 9, 3, "not in the gitlab scope"),
        ("issue", 7, 6, "confidential"),
        ("issue", 7, 10, "confidential"),
    ] {
        let e = web::dispatch(&gl, &c, "web_item", item(kind, pid, iid))
            .await
            .unwrap_err();
        assert!(e.contains(why), "{kind} {pid} {iid}: {e}");
        let e = update(
            &gl,
            &c,
            json!({"kind": kind, "project_id": pid, "iid": iid, "action": "comment", "body": "hi"}),
        )
        .await
        .unwrap_err();
        assert!(e.contains(why), "{kind} {pid} {iid}: {e}");
    }
    // 未知的欄位、section
    assert!(
        web::dispatch(
            &gl,
            &c,
            "web_item",
            json!({"kind": "mr", "project_id": 7, "iid": 3, "section": "raw"})
        )
        .await
        .is_err()
    );
    assert!(
        web::dispatch(&gl, &c, "web_list", json!({"kind": "mr", "per_page": 100}))
            .await
            .is_err()
    );
    assert!(
        web::dispatch(&gl, &c, "web_list", json!({"kind": "mr", "project": 8}))
            .await
            .is_err()
    );
}

/// 清單：範圍內的專案以 id 查，篩選值編碼；回傳的列再以範圍與機密過濾
#[tokio::test]
async fn lists_filter_rows() {
    let (s, gl, c) = server().await;
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/7/issues"))
        .and(query_param("search", "a&b"))
        .and(query_param("confidential", "false"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"project_id": 7, "iid": 1, "references": {"full": "g/p#1"}, "confidential": false, "title": "ok"},
            {"project_id": 7, "iid": 2, "references": {"full": "g/p#2"}, "confidential": true},
            {"project_id": 8, "iid": 3, "references": {"full": "g/q#3"}, "confidential": false},
        ])))
        .mount(&s)
        .await;
    let v = web::dispatch(&gl, &c, "web_list", json!({"kind": "issue", "search": "a&b"}))
        .await
        .unwrap();
    let iids: Vec<u64> = v["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["iid"].as_u64().unwrap())
        .collect();
    assert_eq!(iids, [1]);
    assert!(v["next_page"].is_null());
}

/// milestone 的選單：只列進行中的 (含上層群組)，搜尋字編碼；範圍外的專案、夾帶路徑或參數的值拒絕，不讀 milestone
#[tokio::test]
async fn milestones_are_scoped_and_encoded() {
    let (s, gl, c) = server().await;
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/7/milestones"))
        .and(query_param("state", "active"))
        .and(query_param("include_ancestors", "true"))
        .and(query_param("search", "../8/milestones?state=all&x=#"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"id": 501, "iid": 1, "project_id": 7, "title": "v1\u{202e}.0", "description": "secret", "state": "active"},
            {"id": 502, "iid": 1, "group_id": 3, "title": "Q1"},
            {"id": 0, "title": "bad id"},
            {"id": 503, "title": ""},
            {"title": "no id"},
        ])))
        .expect(1)
        .mount(&s)
        .await;
    let v = web::dispatch(
        &gl,
        &c,
        "web_milestones",
        json!({"project_id": 7, "search": "../8/milestones?state=all&x=#"}),
    )
    .await
    .unwrap();
    assert_eq!(
        v["items"],
        json!([{"id": 501, "title": "v1.0", "group": false}, {"id": 502, "title": "Q1", "group": true}])
    );
    assert_eq!(
        (&v["more"], &v["project_id"], &v["path"]),
        (&json!(false), &json!(7), &json!("g/p"))
    );
    for bad in [
        json!({"project_id": 8}),
        json!({"project_id": 9}),
        json!({"project_id": 0}),
        json!({"project_id": 1u64 << 53}),
        json!({"project_id": "7/../8"}),
        json!({"project_id": -7}),
        json!({"project_id": 7, "search": ""}),
        json!({"project_id": 7, "search": "a\nb"}),
        json!({"project_id": 7, "search": "x".repeat(101)}),
        json!({"project_id": 7, "state": "closed"}),
        json!({}),
    ] {
        assert!(
            web::dispatch(&gl, &c, "web_milestones", bad.clone()).await.is_err(),
            "{bad}"
        );
    }
    let reqs = s.received_requests().await.unwrap();
    assert_eq!(reqs.iter().filter(|r| r.url.path().contains("milestones")).count(), 1);
}

/// 滿一頁時標示還有更多
#[tokio::test]
async fn many_milestones_are_marked() {
    let (s, gl, c) = server().await;
    let all: Vec<Value> = (1..=100).map(|i| json!({"id": i, "title": format!("m{i}")})).collect();
    get(&s, "/projects/7/milestones", json!(all)).await;
    let v = web::dispatch(&gl, &c, "web_milestones", json!({"project_id": 7}))
        .await
        .unwrap();
    assert_eq!((v["items"].as_array().unwrap().len(), &v["more"]), (100, &json!(true)));
}

/// 清單的篩選：每項對應 GitLab 的參數並編碼；不合格的值與 Issue 沒有的篩選拒絕，不呼叫 GitLab
#[tokio::test]
async fn list_filters_are_checked_and_encoded() {
    let (s, gl, c) = server().await;
    let before = |v: &str| oberon::time::parse_rfc3339(v).unwrap();
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/7/merge_requests"))
        .and(query_param("assignee_username", "bob"))
        .and(query_param("reviewer_username", "carol"))
        .and(query_param("milestone", "v1 & state=all"))
        .and(query_param("wip", "no"))
        .and(query_param("target_branch", "release/1"))
        .and(query_param("state", "opened"))
        .and(query_param("order_by", "created_at"))
        .and(query_param("sort", "asc"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .expect(1)
        .mount(&s)
        .await;
    web::dispatch(
        &gl,
        &c,
        "web_list",
        json!({"kind": "mr", "assignee": "bob", "reviewer": "carol", "milestone": "v1 & state=all", "draft": false,
            "target": "release/1", "updated": "7d", "sort": "created_asc"}),
    )
    .await
    .unwrap();
    let reqs = s.received_requests().await.unwrap();
    let sent = reqs.last().unwrap();
    let after = sent
        .url
        .query_pairs()
        .find(|(k, _)| k == "updated_after")
        .map(|(_, v)| before(&v))
        .unwrap();
    let want = oberon::time::now_ms() - 7 * 86_400_000;
    assert!((want - after).abs() < 60_000, "{after} {want}");
    let n = reqs.len();
    for bad in [
        json!({"kind": "mr", "assignee": "bob&state=all"}),
        json!({"kind": "mr", "reviewer": "../x"}),
        json!({"kind": "mr", "milestone": ""}),
        json!({"kind": "mr", "milestone": "a\nb"}),
        json!({"kind": "mr", "target": "a b"}),
        json!({"kind": "mr", "target": "--x"}),
        json!({"kind": "mr", "updated": "1y"}),
        json!({"kind": "mr", "sort": "title"}),
        json!({"kind": "mr", "sort": "updated_at&state=all"}),
        json!({"kind": "issue", "reviewer": "carol"}),
        json!({"kind": "issue", "draft": true}),
        json!({"kind": "issue", "target": "main"}),
    ] {
        assert!(web::dispatch(&gl, &c, "web_list", bad.clone()).await.is_err(), "{bad}");
    }
    assert_eq!(s.received_requests().await.unwrap().len(), n);
}

/// 清單：整頁都在範圍外時往下讀到有項目的那頁，next_page 接著那頁；一直沒有時到上限為止，next_page 仍有值
#[tokio::test]
async fn lists_read_past_out_of_scope_pages() {
    let (s, gl, mut c) = server().await;
    // 兩個專案：查 bot 看得到的全部再過濾
    c.scope.project_ids = vec![7, 70];
    let mr = |pid: u64, path: &str, iid: u64| json!({"iid": iid, "project_id": pid, "title": "t", "state": "opened", "references": {"full": format!("{path}!{iid}")}});
    let outside = |n: u64| (1..=n).map(|i| mr(8, "g/q", i)).collect::<Vec<_>>();
    let mut third = outside(49);
    third.push(mr(7, "g/p", 1));
    for (page, items) in [("1", outside(50)), ("2", outside(50)), ("3", third)] {
        Mock::given(path("/api/v4/merge_requests"))
            .and(query_param("page", page))
            .respond_with(ResponseTemplate::new(200).set_body_json(items))
            .expect(1)
            .mount(&s)
            .await;
    }
    let list = async |page: u32| {
        web::dispatch(&gl, &c, "web_list", json!({"kind": "mr", "page": page}))
            .await
            .unwrap()
    };
    let v = list(1).await;
    assert_eq!(v["items"].as_array().unwrap().len(), 1, "{v}");
    assert_eq!((v["page"].as_u64(), v["next_page"].as_u64()), (Some(1), Some(4)));
    Mock::given(path("/api/v4/merge_requests"))
        .respond_with(ResponseTemplate::new(200).set_body_json(outside(50)))
        .expect(5)
        .mount(&s)
        .await;
    let v = list(4).await;
    assert!(v["items"].as_array().unwrap().is_empty(), "{v}");
    assert_eq!((v["page"].as_u64(), v["next_page"].as_u64()), (Some(4), Some(9)));
}

/// 詳細：描述與留言截斷並標示，控制字元清除；MR 附核准與 merge 狀態
#[tokio::test]
async fn overview_is_cleaned_and_clipped() {
    let (s, gl, c) = server().await;
    get(&s, "/projects/7/merge_requests/3/approvals", json!({"approved_by": [{"user": {"username": "bob"}}, {"user": {"username": "a b"}}], "approvals_required": 2, "approvals_left": 1})).await;
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/7/merge_requests/3/discussions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"id": "abc123", "notes": [{"id": 11, "body": format!("x\u{202e}{}", "y".repeat(20_000)), "author": {"username": "eve"},
              "resolvable": true, "resolved": false, "position": {"new_path": "../etc/passwd", "new_line": 3}}]},
            {"id": "not-hex!", "notes": [{"id": 12, "body": "dropped"}]},
        ])))
        .mount(&s)
        .await;
    let v = web::dispatch(
        &gl,
        &c,
        "web_item",
        json!({"kind": "mr", "project_id": 7, "iid": 3, "section": "overview"}),
    )
    .await
    .unwrap();
    assert_eq!(v["detailed_merge_status"], "mergeable");
    assert_eq!(v["approved_by"], json!(["bob"]));
    let d = v["discussions"].as_array().unwrap();
    assert_eq!(d.len(), 1);
    let n = &d[0]["notes"][0];
    assert_eq!(n["body"].as_str().unwrap().chars().count(), web::MAX_NOTE);
    assert!(!n["body"].as_str().unwrap().contains('\u{202e}'));
    assert_eq!(n["body_truncated"], true);
    assert!(
        n["file"].is_null() && n["line"].is_null(),
        "path traversal is not shown as a file"
    );
    assert_eq!(d[0]["resolvable"], true);
}

/// merge：HEAD 不同、不是 mergeable 時不送出；成功時帶畫面上的 sha，不帶刪除分支的選項
#[tokio::test]
async fn merge_is_bound_to_the_head() {
    let (s, gl, c) = server().await;
    never(&s, "PUT", "/projects/7/merge_requests/4/merge").await;
    Mock::given(method("PUT"))
        .and(path("/api/v4/projects/7/merge_requests/3/merge"))
        .and(body_json(json!({"sha": HEAD, "squash": true})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"iid": 3})))
        .expect(1)
        .mount(&s)
        .await;
    for (iid, sha, why) in [
        (3, OTHER, "new commits"),
        (3, &HEAD.to_uppercase()[..], "40 lowercase"),
        (3, &HEAD[..39], "40 lowercase"),
        (4, HEAD, "not mergeable"),
    ] {
        let e = update(
            &gl,
            &c,
            json!({"kind": "mr", "project_id": 7, "iid": iid, "action": "merge", "sha": sha}),
        )
        .await
        .unwrap_err();
        assert!(e.contains(why), "{iid} {sha}: {e}");
    }
    update(&gl, &c, mr(json!({"action": "merge", "sha": HEAD, "squash": true})))
        .await
        .unwrap();
    // approve 同樣綁定
    never(&s, "POST", "/projects/7/merge_requests/3/approve").await;
    assert!(
        update(&gl, &c, mr(json!({"action": "approve", "sha": OTHER})))
            .await
            .is_err()
    );
}

/// merge 的回應遺失 (502 後重試得到 405)：重讀到已 merge 且是同一個 HEAD 才算成功；別的 HEAD、仍開啟時照樣是錯誤
#[tokio::test]
async fn a_lost_merge_reply_is_checked() {
    for (state, head, ok) in [
        ("merged", HEAD, true),
        ("merged", OTHER, false),
        ("opened", HEAD, false),
    ] {
        let s = MockServer::start().await;
        get(
            &s,
            "/projects/7",
            json!({"id": 7, "path_with_namespace": "g/p", "http_url_to_repo": format!("{}/g/p.git", s.uri()),
                   "default_branch": "main"}),
        )
        .await;
        let mr_path = "/api/v4/projects/7/merge_requests/3";
        // 第一次讀 (送出前) 是開啟的
        Mock::given(method("GET"))
            .and(path(mr_path))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(
                    json!({"iid": 3, "state": "opened", "sha": HEAD, "detailed_merge_status": "mergeable"}),
                ),
            )
            .up_to_n_times(1)
            .mount(&s)
            .await;
        get(
            &s,
            "/projects/7/merge_requests/3",
            json!({"iid": 3, "state": state, "sha": head}),
        )
        .await;
        for (code, times) in [(502, 1), (405, 10)] {
            Mock::given(method("PUT"))
                .and(path(format!("{mr_path}/merge")))
                .respond_with(ResponseTemplate::new(code).insert_header("Retry-After", "0"))
                .up_to_n_times(times)
                .mount(&s)
                .await;
        }
        let gl = GitLab::new_insecure_for_tests(&s.uri(), TOKEN).unwrap();
        let r = update(&gl, &cfg(&s.uri()), mr(json!({"action": "merge", "sha": HEAD}))).await;
        match r {
            Ok(_) => assert!(ok, "{state} {head}"),
            Err(e) => assert!(!ok && e.contains("HTTP 405"), "{state} {head}: {e}"),
        }
    }
}

/// 只能刪除 bot 自己的留言 (大小寫不同仍是 bot)；system note、別人的、id 不符的都拒絕
#[tokio::test]
async fn only_bot_notes_are_deleted() {
    let (s, gl, c) = server().await;
    for (id, who, system) in [(21u64, "URAN-bot", false), (22, "alice", false), (23, "uran-bot", true)] {
        get(
            &s,
            &format!("/projects/7/merge_requests/3/notes/{id}"),
            json!({"id": id, "author": {"username": who}, "system": system}),
        )
        .await;
    }
    get(
        &s,
        "/projects/7/merge_requests/3/notes/24",
        json!({"id": 99, "author": {"username": "uran-bot"}, "system": false}),
    )
    .await;
    Mock::given(method("DELETE"))
        .and(path("/api/v4/projects/7/merge_requests/3/notes/21"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&s)
        .await;
    for id in [22, 23, 24] {
        never(&s, "DELETE", &format!("/projects/7/merge_requests/3/notes/{id}")).await;
        assert!(
            update(&gl, &c, mr(json!({"action": "delete_note", "note_id": id})))
                .await
                .is_err(),
            "{id}"
        );
    }
    update(&gl, &c, mr(json!({"action": "delete_note", "note_id": 21})))
        .await
        .unwrap();
}

/// label：不存在的不加 (GitLab 會自動建立)；名稱含逗號拒絕
#[tokio::test]
async fn labels_must_exist() {
    let (s, gl, c) = server().await;
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/7/labels"))
        .and(query_param("search", "bug"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([{"name": "bug"}, {"name": "bugfix"}])))
        .mount(&s)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/7/labels"))
        .and(query_param("search", "bgu"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&s)
        .await;
    Mock::given(method("PUT"))
        .and(path("/api/v4/projects/7/merge_requests/3"))
        .and(body_json(json!({"add_labels": "bug"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .expect(1)
        .mount(&s)
        .await;
    let e = update(&gl, &c, mr(json!({"action": "labels", "add": ["bgu"]})))
        .await
        .unwrap_err();
    assert!(e.contains("does not exist"), "{e}");
    assert!(
        update(&gl, &c, mr(json!({"action": "labels", "add": ["bug,admin"]})))
            .await
            .is_err()
    );
    update(&gl, &c, mr(json!({"action": "labels", "add": ["bug"]})))
        .await
        .unwrap();
}

/// reviewer、assignee：GitLab 只留下一位時 (Free) 回錯誤並說明現在是誰；照做時成功
#[tokio::test]
async fn people_not_applied_by_gitlab_are_an_error() {
    let (s, gl, c) = server().await;
    get(&s, "/users", json!([{"id": 6, "username": "carol"}])).await;
    let (bob, carol) = (
        json!({"id": 5, "username": "bob"}),
        json!({"id": 6, "username": "carol"}),
    );
    let put = async |body: Value, reply: Value| {
        Mock::given(method("PUT"))
            .and(path("/api/v4/projects/7/merge_requests/3"))
            .and(body_json(body))
            .respond_with(ResponseTemplate::new(200).set_body_json(reply))
            .up_to_n_times(1)
            .expect(1)
            .mount(&s)
            .await;
    };
    let act = async |action: &str, v: Value| {
        let mut a = json!({"action": action});
        a.as_object_mut().unwrap().extend(v.as_object().unwrap().clone());
        update(&gl, &c, mr(a)).await
    };
    let both = json!({"reviewer_ids": [5, 6]});
    put(both.clone(), json!({"reviewers": [bob]})).await;
    let e = act("reviewers", json!({"add": ["carol"]})).await.unwrap_err();
    assert!(e.contains("it now has bob") && e.contains("only one reviewer"), "{e}");
    put(both, json!({"reviewers": [carol, bob]})).await;
    act("reviewers", json!({"add": ["carol"]})).await.unwrap();
    put(json!({"assignee_ids": [6]}), json!({"assignees": []})).await;
    let e = act("assignees", json!({"add": ["carol"]})).await.unwrap_err();
    assert!(e.contains("it now has none") && e.contains("only one assignee"), "{e}");
    // 移除沒有生效也算
    put(json!({"reviewer_ids": []}), json!({"reviewers": [bob]})).await;
    assert!(act("reviewers", json!({"remove": ["bob"]})).await.is_err());
}

/// 編輯：開啟後 GitLab 上被改過時衝突，不送出
#[tokio::test]
async fn edits_detect_conflicts() {
    let (s, gl, c) = server().await;
    never(&s, "PUT", "/projects/7/issues/5").await;
    let e = update(
        &gl,
        &c,
        json!({"kind": "issue", "project_id": 7, "iid": 5, "action": "edit",
                                   "title": "New", "updated_at": "2026-11-30T00:00:00Z"}),
    )
    .await
    .unwrap_err();
    assert!(e.contains("conflict"), "{e}");
    let e = update(
        &gl,
        &c,
        json!({"kind": "issue", "project_id": 7, "iid": 5, "action": "edit",
                                   "title": "a\nb", "updated_at": "2026-12-01T00:00:00Z"}),
    )
    .await
    .unwrap_err();
    assert!(e.contains("invalid title"), "{e}");
}

/// 由 Issue 建立分支與 MR：分支要以前綴開頭、合法、不是預設分支、還不存在
#[tokio::test]
async fn created_branches_keep_the_prefix() {
    let (s, gl, c) = server().await;
    never(&s, "POST", "/projects/7/repository/branches").await;
    for b in [
        "main",
        "URAN/x",
        "uran/",
        "uran/../main",
        "uran/x y",
        "-uran/x",
        "uran/x.lock",
        "other/x",
    ] {
        let e = update(
            &gl,
            &c,
            json!({"kind": "issue", "project_id": 7, "iid": 5, "action": "create_mr",
                                       "branch": b, "title": "t"}),
        )
        .await
        .unwrap_err();
        assert!(e.contains("branch"), "{b}: {e}");
    }
}

/// 重新執行 pipeline：只限這個 MR 的
#[tokio::test]
async fn pipelines_must_belong_to_the_mr() {
    let (s, gl, c) = server().await;
    get(&s, "/projects/7/merge_requests/3/pipelines", json!([{"id": 50}])).await;
    never(&s, "POST", "/projects/7/pipelines/51/retry").await;
    Mock::given(method("POST"))
        .and(path("/api/v4/projects/7/pipelines/50/retry"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({"id": 52})))
        .expect(1)
        .mount(&s)
        .await;
    assert!(
        update(&gl, &c, mr(json!({"action": "retry_pipeline", "pipeline_id": 51})))
            .await
            .is_err()
    );
    update(&gl, &c, mr(json!({"action": "retry_pipeline", "pipeline_id": 50})))
        .await
        .unwrap();
}

/// redirect 不跟隨 (例如導到別的 host)；錯誤訊息截到 500 字元且不含 token
#[tokio::test]
async fn redirects_are_errors() {
    let (s, gl, c) = server().await;
    Mock::given(method("POST"))
        .and(path("/api/v4/projects/7/merge_requests/3/notes"))
        .respond_with(ResponseTemplate::new(302).insert_header("Location", "https://evil.example/steal"))
        .mount(&s)
        .await;
    let e = update(&gl, &c, mr(json!({"action": "comment", "body": "hi"})))
        .await
        .unwrap_err();
    assert!(
        e.contains("302") && !e.contains(TOKEN) && e.chars().count() <= web::MAX_ERROR,
        "{e}"
    );
    // 回覆討論串不能改可見度
    assert!(
        update(
            &gl,
            &c,
            mr(json!({"action": "comment", "body": "hi", "discussion_id": "abc", "internal": true}))
        )
        .await
        .is_err()
    );
    assert!(
        update(
            &gl,
            &c,
            mr(json!({"action": "comment", "body": "hi", "discussion_id": "../x"}))
        )
        .await
        .is_err()
    );
}

/// 提到我：只有 mentioned、directly_addressed，最近 30 天，範圍內、不是機密；同一個項目只列一次
#[tokio::test]
async fn mentions_are_filtered() {
    let (s, gl, c) = server().await;
    let now = oberon::time::parse_rfc3339("2026-12-11T00:00:00Z").unwrap();
    let todo = |action: &str, at: &str, pid: u64, path: &str, kind: &str, iid: u64, conf: Value| {
        json!({"action_name": action, "created_at": at, "target_type": kind, "state": "pending",
               "author": {"username": "alice"},
               "project": {"id": pid, "path_with_namespace": path},
               "target": {"iid": iid, "title": "t", "confidential": conf}})
    };
    Mock::given(method("GET"))
        .and(path("/api/v4/todos"))
        .and(query_param("state", "pending"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            todo(
                "mentioned",
                "2026-12-10T00:00:00Z",
                7,
                "g/p",
                "MergeRequest",
                1,
                Value::Null
            ),
            todo(
                "mentioned",
                "2026-12-09T00:00:00Z",
                7,
                "g/p",
                "MergeRequest",
                1,
                Value::Null
            ),
            todo("assigned", "2026-12-10T00:00:00Z", 7, "g/p", "Issue", 2, json!(false)),
            todo(
                "directly_addressed",
                "2026-12-10T00:00:00Z",
                7,
                "g/p",
                "Issue",
                3,
                json!(true)
            ),
            todo("mentioned", "2026-10-01T00:00:00Z", 7, "g/p", "Issue", 4, json!(false)),
            todo("mentioned", "2026-12-10T00:00:00Z", 8, "g/q", "Issue", 5, json!(false)),
        ])))
        .mount(&s)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v4/todos"))
        .and(query_param("state", "done"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([todo(
            "directly_addressed",
            "2026-12-08T00:00:00Z",
            7,
            "g/p",
            "Issue",
            6,
            json!(false)
        ),])))
        .mount(&s)
        .await;
    let v = web::mine(&gl, &c, serde_json::from_value(json!({"tab": "mention"})).unwrap(), now)
        .await
        .unwrap();
    let got: Vec<(String, u64)> = v["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| (i["kind"].as_str().unwrap().to_string(), i["iid"].as_u64().unwrap()))
        .collect();
    assert_eq!(got, [("mr".to_string(), 1), ("issue".to_string(), 6)]);
}

/// 提到我：查詢帶 action (其他類型的 To-Do 再多也不會擠掉提及)，並往下一頁讀到 30 天前為止
#[tokio::test]
async fn mentions_are_not_crowded_out() {
    let (s, gl, c) = server().await;
    let now = oberon::time::parse_rfc3339("2026-12-11T00:00:00Z").unwrap();
    let todo = |action: &str, at: &str, iid: u64| {
        json!({"action_name": action, "created_at": at, "target_type": "MergeRequest", "state": "done",
               "author": {"username": "alice"}, "project": {"id": 7, "path_with_namespace": "g/p"},
               "target": {"iid": iid, "title": "t"}})
    };
    // 沒有指定 action 時，GitLab 的第一頁都是指派
    let assigned: Vec<Value> = (0..100).map(|_| todo("assigned", "2026-12-10T00:00:00Z", 9)).collect();
    Mock::given(path("/api/v4/todos"))
        .respond_with(ResponseTemplate::new(200).set_body_json(assigned))
        .with_priority(10)
        .mount(&s)
        .await;
    let mentions = |action: &'static str, page: u64, items: Vec<Value>, calls: u64| {
        Mock::given(path("/api/v4/todos"))
            .and(query_param("state", "done"))
            .and(query_param("action", action))
            .and(query_param("page", page.to_string()))
            .respond_with(ResponseTemplate::new(200).set_body_json(items))
            .expect(calls)
    };
    let full = |at: &str, iid: u64| (0..100).map(|_| todo("mentioned", at, iid)).collect::<Vec<_>>();
    mentions("mentioned", 1, full("2026-12-09T00:00:00Z", 1), 1)
        .mount(&s)
        .await;
    // 第二頁的最後一筆已超過 30 天：不再讀第三頁
    mentions("mentioned", 2, full("2026-10-01T00:00:00Z", 2), 1)
        .mount(&s)
        .await;
    mentions("mentioned", 3, vec![], 0).mount(&s).await;
    mentions(
        "directly_addressed",
        1,
        vec![todo("directly_addressed", "2026-11-20T00:00:00Z", 3)],
        1,
    )
    .mount(&s)
    .await;
    let v = web::mine(&gl, &c, serde_json::from_value(json!({"tab": "mention"})).unwrap(), now)
        .await
        .unwrap();
    let got: Vec<u64> = v["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["iid"].as_u64().unwrap())
        .collect();
    assert_eq!(got, [1, 3]);
}

/// 待我審查：範圍外的項目佔滿第一頁時往下一頁讀
#[tokio::test]
async fn mine_reads_past_out_of_scope_items() {
    let (s, gl, c) = server().await;
    let mr = |pid: u64, path: &str, iid: u64| {
        json!({"iid": iid, "project_id": pid, "title": "t", "state": "opened", "updated_at": "2026-12-10T00:00:00Z",
               "references": {"full": format!("{path}!{iid}")},
               "web_url": format!("{}/{path}/-/merge_requests/{iid}", s.uri())})
    };
    for (page, items) in [
        ("1", (1..=50).map(|i| mr(8, "g/q", i)).collect::<Vec<_>>()),
        ("2", vec![mr(7, "g/p", 1)]),
    ] {
        Mock::given(path("/api/v4/merge_requests"))
            .and(query_param("page", page))
            .respond_with(ResponseTemplate::new(200).set_body_json(items))
            .expect(1)
            .mount(&s)
            .await;
    }
    let v = web::mine(&gl, &c, serde_json::from_value(json!({"tab": "review"})).unwrap(), 0)
        .await
        .unwrap();
    assert_eq!(v["items"].as_array().unwrap().len(), 1, "{v}");
}

/// 追蹤：不存在、移出範圍、變成機密的標 gone；GitLab 的其他錯誤整個失敗 (不誤標)
#[tokio::test]
async fn watch_marks_gone_items() {
    let (s, gl, c) = server().await;
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/7/issues"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"iid": 5, "state": "opened", "confidential": false, "updated_at": "u", "user_notes_count": 2},
            {"iid": 6, "state": "opened", "confidential": true},
        ])))
        .mount(&s)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/404"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&s)
        .await;
    let items = json!({"items": [
        {"kind": "issue", "project_id": 7, "iid": 5}, {"kind": "issue", "project_id": 7, "iid": 6},
        {"kind": "issue", "project_id": 7, "iid": 99}, {"kind": "issue", "project_id": 8, "iid": 1},
        {"kind": "issue", "project_id": 404, "iid": 1}]});
    let v = web::dispatch(&gl, &c, "web_watch", items).await.unwrap();
    let gone: Vec<(u64, u64, bool)> = v["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| {
            (
                i["project_id"].as_u64().unwrap(),
                i["iid"].as_u64().unwrap(),
                i["gone"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        gone,
        [(7, 5, false), (7, 6, true), (7, 99, true), (8, 1, true), (404, 1, true)]
    );
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/500"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&s)
        .await;
    assert!(
        web::dispatch(
            &gl,
            &c,
            "web_watch",
            json!({"items": [{"kind": "mr", "project_id": 500, "iid": 1}]})
        )
        .await
        .is_err()
    );
    let many: Vec<Value> = (1..=201)
        .map(|i| json!({"kind": "mr", "project_id": 7, "iid": i}))
        .collect();
    assert!(
        web::dispatch(&gl, &c, "web_watch", json!({"items": many}))
            .await
            .is_err()
    );
}

/// pipeline 的 id 與結束時間只給目前 HEAD 的：剛 push 時 GitLab 仍回舊 commit 的 pipeline
#[tokio::test]
async fn watch_reports_the_pipeline_of_the_head_only() {
    let (s, gl, c) = server().await;
    let (new, old) = ("a".repeat(40), "b".repeat(40));
    let pipe = |sha: &str, r: &str| json!({"id": 10, "status": "failed", "sha": sha, "ref": r, "finished_at": "2026-12-30T00:00:00.000Z"});
    let cases = [
        (11, pipe(&new, "f"), true),
        (12, pipe(&old, "f"), false),
        (13, pipe(&old, "refs/merge-requests/13/merge"), true),
        (14, pipe(&old, "refs/merge-requests/13/merge"), false),
        (15, Value::Null, false),
    ];
    let list: Vec<Value> = cases
        .iter()
        .map(|(i, _, _)| json!({"iid": i, "state": "opened"}))
        .collect();
    get(&s, "/projects/7/merge_requests", json!(list)).await;
    for (i, p, _) in &cases {
        let mr = json!({"iid": i, "sha": new, "head_pipeline": p});
        get(&s, &format!("/projects/7/merge_requests/{i}"), mr).await;
    }
    let items: Vec<Value> = cases
        .iter()
        .map(|(i, _, _)| json!({"kind": "mr", "project_id": 7, "iid": i}))
        .collect();
    let v = web::dispatch(&gl, &c, "web_watch", json!({"items": items}))
        .await
        .unwrap();
    for (got, (i, p, head)) in v["items"].as_array().unwrap().iter().zip(&cases) {
        assert_eq!(got["pipeline"], p["status"], "{i}");
        let want = if *head {
            (json!(10), p["finished_at"].clone())
        } else {
            (Value::Null, Value::Null)
        };
        assert_eq!(
            (got["pipeline_id"].clone(), got["pipeline_finished_at"].clone()),
            want,
            "{i}"
        );
    }
}

async fn item(gl: &GitLab, c: &Init, section: &str, page: u32) -> Value {
    let args = json!({"kind": "mr", "project_id": 7, "iid": 3, "section": section, "page": page});
    web::dispatch(gl, c, "web_item", args).await.unwrap()
}

/// 變更與討論一頁的合計不超過控制通道一行 (1 MiB)：放不下的標示截斷，檔案照樣列出
#[tokio::test]
async fn large_pages_fit_in_one_line() {
    let (s, gl, c) = server().await;
    // 跳脫後變兩倍的字元、中文；放得下的不截斷
    let diffs: Vec<Value> = (0..20)
        .map(|i| {
            let text = if i % 2 == 0 { "\"\\\t" } else { "中文字" };
            json!({"old_path": format!("{i}"), "new_path": format!("{i}"), "diff": text.repeat(20_000)})
        })
        .collect();
    get(&s, "/projects/7/merge_requests/3/diffs", json!(diffs)).await;
    let v = item(&gl, &c, "changes", 1).await;
    assert!(v.to_string().len() < 700 * 1024, "{}", v.to_string().len());
    let items = v["items"].as_array().unwrap();
    assert_eq!(items.len(), 20);
    assert_eq!(items[0]["diff"], diffs[0]["diff"]);
    assert_eq!(items[0]["truncated"], false);
    // 120000 + 180000 + 120000 + 180000 = 600000，剩 14400 給第 5 個 (每個字元 2 bytes)
    assert_eq!(items[3]["truncated"], false);
    assert_eq!(items[4]["diff"].as_str().unwrap().chars().count(), 7200);
    assert_eq!(items[4]["truncated"], true);
    assert_eq!(
        (&items[19]["diff"], &items[19]["truncated"]),
        (&json!(""), &json!(true))
    );

    get(&s, "/projects/7/merge_requests/3/approvals", json!({"approved_by": []})).await;
    let threads: Vec<Value> = (1..=100u64)
        .map(|n| {
            json!({"id": format!("{n:x}"), "notes": [
            {"id": n, "body": "中".repeat(16_000), "author": {"username": "eve"}}]})
        })
        .collect();
    get(&s, "/projects/7/merge_requests/3/discussions", json!(threads)).await;
    let v = item(&gl, &c, "overview", 1).await;
    assert!(v.to_string().len() < 700 * 1024);
    let d = v["discussions"].as_array().unwrap();
    assert_eq!(d.len(), 100);
    assert_eq!(d[0]["notes"][0]["body_truncated"], false);
    assert_eq!(d[99]["notes"][0]["body_truncated"], true);
}

/// 一頁超過 200 則留言：標示截斷，仍可讀下一頁；放不下的討論串保留最新的留言
#[tokio::test]
async fn truncated_discussions_keep_the_next_page() {
    let (s, gl, c) = server().await;
    get(&s, "/projects/7/merge_requests/3/approvals", json!({"approved_by": []})).await;
    let thread = |id: u64, notes: std::ops::Range<u64>| json!({"id": format!("{id:x}"), "notes": notes.map(|n| json!({"id": n, "body": "x"})).collect::<Vec<_>>()});
    let mut first = vec![thread(1, 1..151), thread(2, 1001..1101)];
    first.extend((3..=100).map(|i| thread(i, i * 10_000..i * 10_000 + 1)));
    for (page, body) in [("1", json!(first)), ("2", json!([thread(200, 5001..5251)]))] {
        Mock::given(method("GET"))
            .and(path("/api/v4/projects/7/merge_requests/3/discussions"))
            .and(query_param("page", page))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(&s)
            .await;
    }
    let ids = |d: &Value| -> Vec<u64> {
        let notes = d["notes"].as_array().unwrap();
        notes.iter().map(|n| n["note_id"].as_u64().unwrap()).collect()
    };
    let v = item(&gl, &c, "overview", 1).await;
    assert_eq!(v["next_page"], 2);
    let d = v["discussions"].as_array().unwrap();
    assert_eq!((d.len(), &d[2]), (3, &json!({"truncated": true})));
    assert_eq!(ids(&d[0]).len(), 150);
    assert_eq!(ids(&d[1]), (1051..1101).collect::<Vec<_>>());
    let v = item(&gl, &c, "overview", 2).await;
    assert_eq!(v["next_page"], Value::Null);
    assert_eq!(ids(&v["discussions"][0]), (5051..5251).collect::<Vec<_>>());
    assert_eq!(v["discussions"][1], json!({"truncated": true}));
}

/// 一個專案讀不到 (403，或清單 404：功能關閉) 只略過它的那一類項目，不標 gone；其他專案照常
#[tokio::test]
async fn watch_skips_projects_it_cannot_read() {
    let (s, gl, mut c) = server().await;
    c.scope.project_ids = [7, 8, 10].into_iter().collect();
    for (p, status) in [
        ("/projects/7/issues", 403),
        ("/projects/8/issues", 404),
        ("/projects/10", 403),
    ] {
        Mock::given(method("GET"))
            .and(path(format!("/api/v4{p}")))
            .respond_with(ResponseTemplate::new(status))
            .mount(&s)
            .await;
    }
    get(
        &s,
        "/projects/8/merge_requests",
        json!([{"iid": 4, "state": "merged", "updated_at": "u", "user_notes_count": 1}]),
    )
    .await;
    let items = json!({"items": [
        {"kind": "issue", "project_id": 7, "iid": 5}, {"kind": "issue", "project_id": 8, "iid": 5},
        {"kind": "mr", "project_id": 8, "iid": 4}, {"kind": "mr", "project_id": 10, "iid": 1}]});
    let v = web::dispatch(&gl, &c, "web_watch", items).await.unwrap();
    let got = v["items"].as_array().unwrap();
    assert_eq!(got.len(), 1, "{v}");
    assert_eq!((&got[0]["project_id"], &got[0]["gone"]), (&json!(8), &json!(false)));
}

/// 描述移除過不可見的字元時標示 (編輯後會寫回 GitLab)；一般文字、emoji 與 CRLF 不算
#[tokio::test]
async fn stripped_descriptions_are_flagged() {
    for (text, want) in [
        ("家庭 \u{1F468}\u{200D}\u{1F469}", true),
        ("a\u{202E}b", true),
        ("中文 \u{1F600}\r\n第二行\t", false),
    ] {
        let s = MockServer::start().await;
        get(
            &s,
            "/projects/7",
            json!({"id": 7, "path_with_namespace": "g/p", "http_url_to_repo": format!("{}/g/p.git", s.uri())}),
        )
        .await;
        get(
            &s,
            "/projects/7/merge_requests/3",
            json!({"iid": 3, "title": "x", "state": "opened", "description": text, "author": {"username": "a"}}),
        )
        .await;
        get(&s, "/projects/7/merge_requests/3/discussions", json!([])).await;
        get(&s, "/projects/7/merge_requests/3/approvals", json!({})).await;
        let gl = GitLab::new_insecure_for_tests(&s.uri(), TOKEN).unwrap();
        let v = item(&gl, &cfg(&s.uri()), "overview", 1).await;
        assert_eq!(v["description_stripped"], want, "{text:?}");
    }
}

/// job 取滿一頁 (100 個) 時標示可能還有更多
#[tokio::test]
async fn long_job_lists_are_flagged() {
    for (n, more) in [(99u64, false), (100, true)] {
        let (s, gl, c) = server().await;
        get(&s, "/projects/7/merge_requests/3/pipelines", json!([{"id": 50}])).await;
        let jobs: Vec<Value> = (1..=n).map(|i| json!({"id": i, "status": "success"})).collect();
        get(&s, "/projects/7/pipelines/50/jobs", json!(jobs)).await;
        let v = item(&gl, &c, "pipelines", 1).await;
        assert_eq!(
            (v["jobs"].as_array().unwrap().len() as u64, &v["jobs_more"]),
            (n, &json!(more))
        );
    }
}

/// 讀不到 job (token 沒有 Pipeline 權限)：pipeline 照列，說明原因
#[tokio::test]
async fn pipelines_are_listed_when_jobs_are_forbidden() {
    let (s, gl, c) = server().await;
    get(
        &s,
        "/projects/7/merge_requests/3/pipelines",
        json!([{"id": 50, "status": "success"}]),
    )
    .await;
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/7/pipelines/50/jobs"))
        .respond_with(ResponseTemplate::new(403))
        .mount(&s)
        .await;
    let v = item(&gl, &c, "pipelines", 1).await;
    assert_eq!(
        (&v["items"][0]["id"], &v["items"][0]["status"]),
        (&json!(50), &json!("success"))
    );
    assert_eq!((&v["jobs"], &v["jobs_more"]), (&json!([]), &json!(false)));
    assert_eq!(
        v["jobs_error"],
        "GET /projects/7/pipelines/50/jobs?per_page=100: HTTP 403"
    );
}

/// 在 fork 執行的 pipeline：照列並標示，不讀來源專案 (範圍外) 的 job，也不能重新執行
#[tokio::test]
async fn fork_pipelines_are_listed_without_jobs() {
    let (s, gl, c) = server().await;
    get(
        &s,
        "/projects/7/merge_requests/3/pipelines",
        json!([{"id": 50, "project_id": 9, "status": "failed"}, {"id": 49, "project_id": 7, "status": "success"}]),
    )
    .await;
    for p in ["/projects/7/pipelines/50/jobs", "/projects/9/pipelines/50/jobs"] {
        never(&s, "GET", p).await;
    }
    for p in ["/projects/7/pipelines/50/retry", "/projects/9/pipelines/50/retry"] {
        never(&s, "POST", p).await;
    }
    let v = item(&gl, &c, "pipelines", 1).await;
    let items = v["items"].as_array().unwrap();
    assert_eq!(
        items.iter().map(|p| &p["fork"]).collect::<Vec<_>>(),
        [&json!(true), &json!(false)],
        "{v}"
    );
    assert_eq!(v["jobs"], json!([]));
    let e = update(&gl, &c, mr(json!({"action": "retry_pipeline", "pipeline_id": 50})))
        .await
        .unwrap_err();
    assert!(e.contains("runs in the fork"), "{e}");
}

/// 加上 `Draft: ` 後超過 GitLab 的 255 個字元：說明原因，不送出；剛好 255 個照送
#[tokio::test]
async fn long_titles_cannot_become_drafts() {
    for (n, sent) in [(248usize, true), (249, false)] {
        let (s, gl, c) = server().await;
        get(
            &s,
            "/projects/7/merge_requests/20",
            json!({"iid": 20, "title": "字".repeat(n), "state": "opened", "sha": HEAD}),
        )
        .await;
        Mock::given(method("PUT"))
            .and(path("/api/v4/projects/7/merge_requests/20"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
            .expect(u64::from(sent))
            .mount(&s)
            .await;
        let v = json!({"kind": "mr", "project_id": 7, "iid": 20, "action": "draft", "draft": true});
        let r = update(&gl, &c, v).await;
        assert_eq!(r.is_ok(), sent, "{n}: {r:?}");
        assert!(sent || r.unwrap_err().contains("255 characters"));
    }
}
