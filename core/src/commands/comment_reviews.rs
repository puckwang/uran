//! 送出前的審核 (`docs/web/reviews.md`)：agent 的留言、label 與 reviewer 的變更先存下、WebUI 的 `reviews.*`、由 daemon 送出。
//! 只有使用者按過送出的內容會到 GitLab；送出時依目前的設定再檢查一次。

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uran_web_proto::Username;
use uran_web_proto::reviews::{
    ChangeItem, Choice, Keep, ReviewChange, ReviewDecide, ReviewDecided, ReviewSubmit, ReviewView,
};

use super::Context;
use super::daemon::{self, Env};
use super::oberon::{self, CallError, Oberon};
use super::web::{Masker, OpResult, audit_first, fit, id_i64, internal, to_value};
use crate::approval_text::one_line;
use crate::config::{GitlabConfig, Permission};
use crate::error::{Error, Result};
use crate::tasks::Store;
use crate::tasks::comment_reviews::{CommentReview, NewReview, Saved};

/// 附給 agent 的清單：最多幾則、每則幾個字元
const TOLD_LISTED: usize = 20;
const BRIEF: usize = 80;

/// 要存的一則留言
pub(super) struct Draft<'a> {
    pub task_id: i64,
    pub kind: &'a str,
    pub project_id: u64,
    pub path: &'a str,
    pub iid: u64,
    pub source: &'a str,
    /// 位置與討論串 (不含內文)
    pub call: Value,
    /// agent 的原文 (已確認能送出)
    pub body: &'a str,
    /// 不同時同樣的內容另存一則 (MR 有新的 commit)
    pub round: &'a str,
}

/// 這則留言要不要先給使用者審查：設定開啟，而且使用者有地方看 (WebUI 啟用，或在對話中)。
/// 設定讀不到時不送出 (fail closed)
///
/// 帶 `approval` 重送的略過審查，只限留言的權限為詢問 (接著會檢查並用掉那個核准)：不詢問時沒有人看過它，照樣審查
pub(super) fn wanted(env: &Env, agent: &str, session: &str, approval: Option<i64>, kind: &str) -> Result<bool> {
    let g = env.gitlab();
    let approved = approval.is_some() && g.permission("comment") == Permission::Ask;
    Ok(!approved && g.comments(kind) == Permission::Ask && reviewable(env, agent, session)?)
}

/// 使用者有地方審核：WebUI 啟用，或在對話中
pub(super) fn reviewable(env: &Env, agent: &str, session: &str) -> Result<bool> {
    Ok(super::chat::live_turn(agent, session).is_some() || env.config_or("nothing can be sent")?.web.enabled)
}

/// label、reviewer 的變更 (`comment_reviews` 的 `body`、`edited`)
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    add: Vec<String>,
    remove: Vec<String>,
}

pub(super) fn change_body(add: &[String], remove: &[String]) -> Result<String> {
    // 重複的只留一個：使用者逐項決定時，拿掉的不會由另一個帶出去
    let once = |l: &[String]| {
        let mut out: Vec<String> = Vec::new();
        for x in l {
            if !out.contains(x) {
                out.push(x.clone());
            }
        }
        out
    };
    let c = Change {
        add: once(add),
        remove: once(remove),
    };
    serde_json::to_string(&c).map_err(|e| Error::new(e.to_string()))
}

fn is_change(source: &str) -> bool {
    matches!(source, "labels" | "reviewers")
}

/// 存下的變更：讀不懂的不送
fn change_of(text: &str) -> Result<Change> {
    serde_json::from_str(text).map_err(|_| Error::new("invalid change record"))
}

/// 加上後會讓 bot 開始工作的：觸發 label、把 bot 指定為 reviewer
fn starts_work(g: &GitlabConfig, c: &CommentReview, name: &str) -> bool {
    match c.source.as_str() {
        "reviewers" => name.eq_ignore_ascii_case(&g.bot_username) && g.mr.triggers.iter().any(|t| t == "reviewer"),
        _ => {
            let label = if c.kind == "mr" { &g.mr.label } else { &g.issue.label };
            !label.is_empty() && name.eq_ignore_ascii_case(label)
        }
    }
}

fn change_view(g: &GitlabConfig, c: &CommentReview, mask: &Masker) -> Option<ReviewChange> {
    if !is_change(&c.source) {
        return None;
    }
    let all = change_of(&c.body).unwrap_or_default();
    let kept = change_of(c.text()).unwrap_or_default();
    let items = |l: &[String], kept: &[String], add: bool| {
        l.iter()
            .map(|n| ChangeItem {
                name: mask.field(n),
                keep: kept.contains(n),
                starts: add && starts_work(g, c, n),
            })
            .collect()
    };
    Some(ReviewChange {
        add: items(&all.add, &kept.add, true),
        remove: items(&all.remove, &kept.remove, false),
    })
}

/// 使用者留下的項目 (以順序指定)；`None`：全部留下，不另外記
fn kept(body: &str, keep: &Keep) -> std::result::Result<Option<String>, String> {
    let all = change_of(body).map_err(|e| e.0)?;
    let pick = |l: &[String], at: &[u8]| -> std::result::Result<Vec<String>, String> {
        at.iter()
            .map(|i| {
                l.get(usize::from(*i))
                    .cloned()
                    .ok_or_else(|| "no such item in this change".to_string())
            })
            .collect()
    };
    let c = Change {
        add: pick(&all.add, &keep.add)?,
        remove: pick(&all.remove, &keep.remove)?,
    };
    if c.add.is_empty() && c.remove.is_empty() {
        return Err("keep at least one item, or leave the whole change out".into());
    }
    if c.add.len() == all.add.len() && c.remove.len() == all.remove.len() {
        return Ok(None);
    }
    serde_json::to_string(&c).map(Some).map_err(|e| e.to_string())
}

/// `label +a −b`：`left` 為變更的項目
fn change_text(source: &str, c: &Change) -> String {
    let names = c
        .add
        .iter()
        .map(|n| format!("+{n}"))
        .chain(c.remove.iter().map(|n| format!("−{n}")));
    format!(
        "{} {}",
        if source == "labels" { "label" } else { "reviewer" },
        names.collect::<Vec<_>>().join(" ")
    )
}

/// 沒有送出的部分：整則，或變更中被拿掉的項目
fn refused(c: &CommentReview) -> String {
    if !is_change(&c.source) {
        return format!("「{}」", one_line(&c.body, BRIEF));
    }
    let mut left = change_of(&c.body).unwrap_or_default();
    if c.state != "dropped" {
        let kept = change_of(c.text()).unwrap_or_default();
        left.add.retain(|n| !kept.add.contains(n));
        left.remove.retain(|n| !kept.remove.contains(n));
    }
    format!("「{}」", one_line(&change_text(&c.source, &left), 2 * BRIEF))
}

/// 存下一則，回給 agent 的結果
pub(super) fn save(store: &Store, agent: &str, session: &str, d: &Draft<'_>) -> Result<Value> {
    let call = d.call.to_string();
    let hash = daemon::payload_hash(
        &json!({"agent": agent, "kind": d.kind, "project_id": d.project_id, "iid": d.iid,
        "source": d.source, "call": d.call, "body": d.body, "round": d.round}),
    );
    let chat = super::chat::live_turn(agent, session).map(|(c, _)| c);
    let saved = store.review_add(&NewReview {
        agent,
        chat: chat.as_deref(),
        task_id: d.task_id,
        kind: d.kind,
        project_id: d.project_id,
        path: d.path,
        iid: d.iid,
        source: d.source,
        call: &call,
        body: d.body,
        hash: &hash,
    })?;
    Ok(match saved {
        Saved::New(id) => {
            if d.task_id > 0 {
                store.event(d.task_id, agent, &format!("{} saved for review {id}", d.source))?;
            }
            json!({"review": id, "note": "saved for the user's review and not on GitLab yet: the user picks what to send. Keep working; do not repeat it in your reply, send it another way or ask for approval. If the user leaves it out, uran tells you in a later turn"})
        }
        Saved::Same(id) => json!({"review": id, "note": "this already waits for the user's review"}),
        Saved::Dropped(id) => {
            json!({"review": id, "note": "the user already chose not to send this; it was not saved again"})
        }
    })
}

/// 使用者不送的、還沒告訴 agent 的：(id, 接在提示後面的一行)
pub(super) fn dropped(store: &Store, chat: &str) -> (Vec<i64>, String) {
    let list = store.reviews_untold(chat).unwrap_or_default();
    if list.is_empty() {
        return (Vec::new(), String::new());
    }
    let mut names: Vec<String> = list
        .iter()
        .take(TOLD_LISTED)
        .map(|c| format!("{}{}", c.item(), refused(c)))
        .collect();
    if list.len() > TOLD_LISTED {
        names.push(format!("另外 {} 則", list.len() - TOLD_LISTED));
    }
    let text = format!(
        "\n\n[uran] 使用者審核後決定不送出這些 (留言，或 label、reviewer 的變更)，不要再提出：{}。",
        names.join("、")
    );
    (list.iter().map(|c| c.id).collect(), text)
}

// ---------------------------------------------------------------- WebUI

fn view(g: &GitlabConfig, c: &CommentReview, mask: &Masker) -> ReviewView {
    let call: Value = serde_json::from_str(&c.call).unwrap_or_default();
    let at = &call["position"];
    ReviewView {
        id: c.id as u64,
        agent: mask.field(&c.agent),
        chat: c.chat.clone(),
        kind: c.kind.clone(),
        project_id: c.project_id,
        path: mask.field(&c.path),
        iid: c.iid,
        source: c.source.clone(),
        file: at["path"].as_str().map(|p| mask.field(p)),
        line: at["line"].as_u64(),
        old_side: at["side"] == "old",
        discussion: call["discussion"].as_str().map(str::to_string),
        reply_to: call["reply_to"].as_u64(),
        change: change_view(g, c, mask),
        body: if is_change(&c.source) {
            String::new()
        } else {
            mask.editable(c.text())
        },
        edited: c.edited.is_some(),
        choice: match c.choice.as_deref() {
            Some("send") => Some(Choice::Send),
            Some("drop") => Some(Choice::Drop),
            _ => None,
        },
        state: if c.state == "queued" { "sending" } else { &c.state }.to_string(),
        note: c.note.as_deref().map(|n| mask.field(n)),
        created_ms: c.created_ms,
        updated_ms: c.updated_ms,
    }
}

/// `reviews.list`：還沒處理完的在前，接著是最近處理完的 (遮蔽秘密；前端以安全的設定渲染)
pub(super) fn list(store: &Store, g: &GitlabConfig, mask: &Masker) -> OpResult {
    let mut all = store.reviews_open().map_err(internal)?;
    all.extend(store.reviews_done().map_err(internal)?);
    to_value(fit(all.iter().map(|c| view(g, c, mask))))
}

fn open(store: &Store, id: i64) -> std::result::Result<CommentReview, String> {
    store
        .review(id)
        .map_err(internal)?
        .filter(|c| c.state == "open")
        .ok_or_else(|| format!("review {id} is not waiting"))
}

/// `reviews.decide`：記下送、不送與修改。沒有送出任何東西
pub(super) fn decide(ctx: &Context, store: &Store, mask: &Masker, actor: &Username, a: &ReviewDecide) -> OpResult {
    let c = open(store, id_i64(a.id))?;
    let edited = match &a.text {
        _ if is_change(&c.source) => {
            if a.text.is_some() {
                return Err("a label or reviewer change has no text".into());
            }
            match &a.keep {
                None => c.edited.clone(),
                Some(k) => kept(&c.body, k)?,
            }
        }
        _ if a.keep.is_some() => return Err("a comment has no items to keep".into()),
        None => c.edited.clone(),
        Some(t) if t.as_str() == c.body => None,
        Some(t) => {
            let t = t.as_str();
            // 遮蔽過的內容不能連遮蔽記號一起存回去
            mask.check_edit(c.text(), t)?;
            if mask.has_secret(t) || mask.editable(t) != t {
                return Err("the comment contains a uran secret or hidden characters".into());
            }
            if let Some(s) = crate::sanitize::key_spots(t).first() {
                return Err(format!(
                    "line {} looks like a key ({}); remove it first",
                    s.line, s.kind
                ));
            }
            Some(t.to_string())
        }
    };
    let choice = a.choice.map(|c| match c {
        Choice::Send => "send",
        Choice::Drop => "drop",
    });
    audit_first(
        ctx,
        "web",
        Some(actor),
        json!({"op": "reviews.decide", "id": c.id, "choice": choice, "edited": edited.is_some()}),
    )?;
    let at = store
        .review_decide(c.id, choice, edited.as_deref())
        .map_err(internal)?
        .ok_or_else(|| format!("review {} is not waiting", c.id))?;
    to_value(ReviewDecided { updated_ms: at })
}

/// `reviews.submit`：送出決定好的，其他的不送。交給 daemon 依序送出
pub(super) fn submit(ctx: &Context, store: &Store, actor: &Username, a: &ReviewSubmit) -> OpResult {
    let shown: Vec<(i64, i64)> = a.items.iter().map(|i| (id_i64(i.id), i.updated_ms)).collect();
    let ids: Vec<i64> = shown.iter().map(|(id, _)| *id).collect();
    let texts: Vec<Value> = ids
        .iter()
        .filter_map(|id| store.review(*id).ok().flatten())
        .map(|c| {
            json!({"id": c.id, "agent": c.agent, "kind": c.kind, "project_id": c.project_id, "iid": c.iid,
                "choice": c.choice, "edited": c.edited.is_some(), "sha256": crate::assets::sha256_hex(c.text().as_bytes())})
        })
        .collect();
    audit_first(
        ctx,
        "web",
        Some(actor),
        json!({"op": "reviews.submit", "comments": texts}),
    )?;
    let done = store.review_submit(&shown).map_err(|e| e.0)?;
    for c in &done {
        if c.task_id > 0 {
            let what = if c.choice.as_deref() == Some("send") {
                "sends"
            } else {
                "drops"
            };
            let _ = store.event(
                c.task_id,
                &format!("web:{}", actor.as_str()),
                &format!("review {what} {}", c.id),
            );
        }
    }
    daemon::wake_replies();
    Ok(json!({}))
}

// ---------------------------------------------------------------- 送出

/// daemon 啟動時：上一次送到一半的
pub(super) fn recover(store: &Store) {
    let _ = store.reviews_recover(
        "uran stopped while sending; it may already be on GitLab, so check there before sending again",
    );
}

/// 依序送出使用者送出的。同一個 MR、Issue 有一則暫時送不出去時，後面的也等 (審查的總結要在最後)
pub(super) fn send_queued(store: &Store, env: &Env, link: &Oberon) {
    let (Some(_pass), Some(_held)) = (super::restart::enter(), super::restart::hold()) else {
        return;
    };
    let Ok(list) = store.reviews_queued() else { return };
    if list.is_empty() {
        return;
    }
    let mut waiting: Vec<(String, u64, u64)> = Vec::new();
    // 有留言沒送成的 (Agent、MR)：它之後的總結與要求修改也交還，不單獨送出
    let mut returned: Vec<(String, u64, u64)> = Vec::new();
    for c in list {
        let item = (c.kind.clone(), c.project_id, c.iid);
        if waiting.contains(&item) || !matches!(store.review_take(c.id), Ok(true)) {
            continue;
        }
        let whose = (c.agent.clone(), c.project_id, c.iid);
        let closing = matches!(c.source.as_str(), "reviewed" | "request_changes");
        let sent = if closing && returned.contains(&whose) {
            Err(CallError::Failed(Error::new(
                "an earlier comment on this merge request was not sent; check it, then send this again",
            )))
        } else {
            send(store, env, link, &c)
        };
        let (state, note) = match sent {
            Ok(()) => ("sent", None),
            Err(CallError::NotSent(e) | CallError::NotApplied(e)) => {
                waiting.push(item);
                ("queued", Some(env.agent_error(e)))
            }
            Err(CallError::Unknown(e)) => (
                "open",
                Some(format!(
                    "{}; it may already be on GitLab, so check there before sending again",
                    env.agent_error(e)
                )),
            ),
            Err(CallError::Failed(e)) => ("open", Some(env.agent_error(e))),
        };
        if state == "open" && c.kind == "mr" {
            returned.push(whose);
        }
        let note = note.map(|n| one_line(&n, 300));
        if let Err(e) = store.review_done(c.id, state, note.as_deref()) {
            dlog!("comment review {}: {}", c.id, crate::sanitize::terminal_safe(&e.0));
        }
        if state != "queued" {
            if c.task_id > 0 {
                let _ = store.event(
                    c.task_id,
                    "uran",
                    &format!("review {} {}", if state == "sent" { "sent" } else { "failed" }, c.id),
                );
            }
            if let Some(home) = env.home.as_ref()
                && let Ok(a) = crate::audit::Audit::open_host(&home.root)
            {
                a.record(
                    "comment_review",
                    json!({"id": c.id, "agent": c.agent, "kind": c.kind, "project_id": c.project_id, "iid": c.iid,
                        "result": state, "sha256": crate::assets::sha256_hex(c.text().as_bytes())}),
                );
            }
        }
    }
}

/// 依目前的設定檢查：審查期間收緊的 (移出範圍、關閉留言、移除觸發者) 立即生效
fn allowed(store: &Store, env: &Env, c: &CommentReview) -> Result<()> {
    let g = env.gitlab();
    match c.source.as_str() {
        "labels" => {
            if g.labels() == Permission::Deny {
                return Err(Error::new("changing labels is off (gitlab.label_any is deny)"));
            }
            if c.kind == "mr" {
                g.require(g.allow.mr_update, "mr_update")?;
            } else {
                g.require(g.allow.issue_update, "issue_update")?;
            }
        }
        "reviewers" => g.require(g.allow.mr_update, "mr_update")?,
        _ => g.require(g.allow.comment, "comment")?,
    }
    env.terms().check_new()?;
    if c.task_id > 0 {
        let t = store
            .get(c.task_id)?
            .ok_or_else(|| Error::new("the task no longer exists"))?;
        env.terms().check_run(&t, true)?;
        let ext = t
            .ext
            .as_ref()
            .ok_or_else(|| Error::new("the task is not from GitLab"))?;
        daemon::still_allowed(&g, &t.source, ext)?;
        // 任務在別的專案開的 MR：那個專案也要還在範圍內
        return if ext.project_id == c.project_id {
            Ok(())
        } else {
            daemon::check_kind_scope(&g, &c.kind, c.project_id, &c.path)
        };
    }
    if !is_change(&c.source) && g.comment_any != "ask" && g.comment_any != "allow" {
        return Err(Error::new(
            "commenting outside tasks is off (gitlab.comment_any is deny)",
        ));
    }
    daemon::check_kind_scope(&g, &c.kind, c.project_id, &c.path)
}

/// 送出使用者留下的 label、reviewer
fn send_change(env: &Env, link: &Oberon, c: &CommentReview) -> std::result::Result<(), CallError> {
    let ch = change_of(c.text()).map_err(CallError::Failed)?;
    let (op, call) = if c.source == "labels" {
        let call = json!({"kind": c.kind, "project_id": c.project_id, "iid": c.iid,
            "add_labels": ch.add, "remove_labels": ch.remove});
        ("set_labels", call)
    } else {
        daemon::check_reviewers(&env.gitlab(), &ch.add).map_err(CallError::Failed)?;
        let call = json!({"project_id": c.project_id, "iid": c.iid,
            "add_reviewers": ch.add, "remove_reviewers": ch.remove});
        ("mr_update", call)
    };
    link.call_round(op, call, oberon::COMMENT_TIMEOUT, &round(c)).map(drop)
}

/// 每次由使用者送出的都不當成重送：退回後再送一次也是新的
fn round(c: &CommentReview) -> String {
    format!("review {} {}", c.id, c.updated_ms)
}

/// 這個 MR 上有等使用者送出的 draft note：審查的總結不能一起送出或刪除它們。讀不到時當作有
fn has_drafts(store: &Store, env: &Env, c: &CommentReview) -> bool {
    env.gitlab().mr.comment_draft
        || store.open_drafts().map_or(true, |l| {
            l.iter().any(|d| {
                store.get(d.task_id).map_or(true, |t| {
                    t.and_then(|t| t.ext)
                        .is_some_and(|e| e.kind == "mr" && e.project_id == c.project_id && e.iid == c.iid)
                })
            })
        })
}

fn send(store: &Store, env: &Env, link: &Oberon, c: &CommentReview) -> std::result::Result<(), CallError> {
    allowed(store, env, c).map_err(CallError::Failed)?;
    if is_change(&c.source) {
        return send_change(env, link, c);
    }
    let body = daemon::clean_comment(env, &c.kind, c.text())
        .and_then(|b| daemon::decorated(env, &c.agent, &b, ""))
        .map_err(CallError::Failed)?;
    let mut call: Value =
        serde_json::from_str(&c.call).map_err(|_| CallError::Failed(Error::new("invalid comment record")))?;
    call["project_id"] = json!(c.project_id);
    call["iid"] = json!(c.iid);
    let round = round(c);
    if c.source == "reviewed" {
        call["action"] = json!("reviewed");
        // 不帶時 GitLab 把 bot 的 reviewer 狀態設為 Reviewed
        if has_drafts(store, env, c) {
            call["keep_drafts"] = json!(true);
        }
        // 審查的總結不能是 internal：internal 設定時只送固定文字
        call["body"] = json!(if env.gitlab().comment_visibility == "public" {
            body.as_str()
        } else {
            crate::notices::REVIEW_DONE
        });
        return link
            .call_round("review", call, oberon::COMMENT_TIMEOUT, &round)
            .map(drop);
    }
    call["kind"] = json!(c.kind);
    call["body"] = json!(body);
    daemon::force_internal(env, &mut call);
    link.call_round("comment", call, oberon::COMMENT_TIMEOUT, &round)
        .map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 以順序留下項目：不在變更裡的、全部拿掉的都拒絕；全部留下不算改過
    #[test]
    fn only_listed_items_can_be_kept() {
        let body = change_body(&["a".into(), "b".into(), "a".into()], &["c".into()]).unwrap();
        let keep = |add: &[u8], remove: &[u8]| {
            kept(
                &body,
                &Keep {
                    add: add.to_vec(),
                    remove: remove.to_vec(),
                },
            )
        };
        assert_eq!(keep(&[0, 1], &[0]), Ok(None));
        assert_eq!(keep(&[1], &[]), Ok(Some(r#"{"add":["b"],"remove":[]}"#.into())));
        for (add, remove) in [(&[][..], &[][..]), (&[2], &[]), (&[0], &[1]), (&[255], &[0])] {
            assert!(keep(add, remove).is_err(), "{add:?} {remove:?}");
        }
        assert!(
            kept(
                "text",
                &Keep {
                    add: vec![0],
                    remove: vec![]
                }
            )
            .is_err()
        );
    }
}
