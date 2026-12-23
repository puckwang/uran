//! WebUI 的留言審查：MR 任務上 bot 的 draft note (`tasks.drafts`、`tasks.draft_publish`、`tasks.draft_delete`，
//! `gitlab.mr.comment_draft`) 與 agent 提出的回覆 (`approvals.reply`、回覆的 `approvals.decide`，`propose_reply`)。
//!
//! draft note 一律經 daemon 的 oberon 連線：core 先確認是 MR 任務 (project、iid 取自任務，不由 titania 提供)，
//! oberon 再以 GitLab 的清單確認 draft id 屬於這個 MR。送出只送使用者看過的 id (逐則送出，不用 bulk_publish)。

use std::sync::Arc;

use serde_json::{Value, json};
use uran_web_proto::Username;
use uran_web_proto::agents::Sha256Hex;
use uran_web_proto::review::{
    ApprovalFull, DraftDelete, DraftList, DraftPublish, KeyHit, KeyWarning, MAX_DRAFTS_SHOWN, MAX_KEY_HITS, Published,
    ReplyView,
};
use uran_web_proto::wire::{Decide, Id};

use super::Context;
use super::daemon::{REPLY_ACTION, ReplyDetail};
use super::oberon::{self, Oberon};
use super::web::{Masker, OpResult, audit_first, id_i64, internal, to_value};
use crate::config::GitlabConfig;
use crate::tasks::{Approval, External, Status, Store};

/// draft note 的顯示上限 (字元；oberon 已截到 10,000)
const MAX_DRAFT_CHARS: usize = 10_000;

/// MR 任務的 MR (不存在、不是 MR 任務：錯誤，不呼叫 oberon)
fn mr_of(store: &Store, id: Id) -> Result<External, String> {
    let t = store
        .get(id_i64(id))
        .map_err(internal)?
        .ok_or_else(|| format!("task {} does not exist", id.get()))?;
    match t.ext {
        Some(ext) if ext.kind == "mr" && ext.project_id > 0 && ext.iid > 0 => Ok(ext),
        _ => Err(format!("task {} is not a merge request task", id.get())),
    }
}

fn args(ext: &External, draft_id: Option<u64>) -> Value {
    let mut a = json!({"project_id": ext.project_id, "iid": ext.iid});
    if let Some(d) = draft_id {
        a["draft_id"] = json!(d);
    }
    a
}

/// `tasks.drafts`：bot 在這個 MR 上的 draft note (遮蔽秘密；前端以純文字顯示)。
/// 每則標上建立它的任務與那個任務是否已結束 (前端的「全部送出」預設不送別的或已結束的任務的 draft)；
/// GitLab 上的清單完整時，追蹤中、這個 MR 上已不存在的 draft 記為 `draft gone` (鈴鐺不再提醒)；
/// 只看向 oberon 取清單前已記錄的 draft (取清單期間新建的不在清單裡，不是不存在)
pub(super) fn drafts(store: &Store, link: &Oberon, mask: &Masker, id: Id) -> OpResult {
    let ext = mr_of(store, id)?;
    let mut list = list_synced(store, link, &ext).map_err(|e| mask.field(&e))?;
    list.drafts.truncate(MAX_DRAFTS_SHOWN);
    for d in &mut list.drafts {
        d.note = mask.text(&d.note, MAX_DRAFT_CHARS);
        d.path = d.path.as_deref().map(|p| mask.field(p));
        (d.task_id, d.task_ended) = owner(store, d.id);
    }
    to_value(list)
}

/// 向 GitLab 取這個 MR 的 draft 清單，並把已不存在的記為 `draft gone` ([`forget_gone`])
fn list_synced(store: &Store, link: &Oberon, ext: &External) -> Result<DraftList, String> {
    let before = store.last_event_id().map_err(internal)?;
    let v = link
        .call("drafts", args(ext, None), oberon::COMMENT_TIMEOUT)
        .map_err(|e| e.0)?;
    // oberon 的結果也嚴格解析 (多的欄位、型別不對都是錯誤)
    let list: DraftList =
        serde_json::from_value(v).map_err(|e| format!("oberon returned an invalid draft list: {e}"))?;
    if list.total == list.drafts.len() as u64 {
        forget_gone(store, ext, &list, before);
    }
    Ok(list)
}

/// 追蹤中的 draft 與 GitLab 對齊 (daemon 定期呼叫)：直接在 GitLab 送出或刪除的，不必打開任務面板，鈴鐺也不再提醒。
/// 每個有追蹤中 draft 的 MR 查一次；讀不到的 MR 維持原樣 (不當作已不存在)，其他 MR 照常，回傳各個錯誤
pub(super) fn sync_drafts(store: &Store, cfg: &GitlabConfig, link: &Oberon) -> crate::error::Result<Vec<String>> {
    if !cfg.enabled {
        return Ok(Vec::new());
    }
    let mut mrs = std::collections::BTreeMap::new();
    for d in store.open_drafts()? {
        if let Some(ext) = store.get(d.task_id)?.and_then(|t| t.ext)
            && ext.kind == "mr"
            && cfg.contains(ext.project_id, &ext.path)
        {
            mrs.insert((ext.project_id, ext.iid), ext);
        }
    }
    Ok(mrs
        .into_iter()
        .filter_map(|((project, iid), ext)| {
            let e = list_synced(store, link, &ext).err()?;
            Some(format!("project {project} !{iid}: {e}"))
        })
        .collect())
}

/// 建立這則 draft 的任務與它是否已結束而沒有完成 (失敗、取消；被新的 commit 取代也是取消)
fn owner(store: &Store, draft_id: u64) -> (Option<u64>, bool) {
    let Ok(Some(task)) = store.draft_owner(draft_id) else {
        return (None, false);
    };
    let ended = store
        .get(task)
        .ok()
        .flatten()
        .is_some_and(|t| matches!(t.status, Status::Failed | Status::Cancelled));
    (u64::try_from(task).ok(), ended)
}

/// 追蹤中、屬於這個 MR (建立它的任務是這個 MR 的任務)、GitLab 上已沒有的 draft：記為 `draft gone`
/// (使用者送出或在 GitLab 上刪除了)。只在清單完整時呼叫；`before` 之後才記錄的 draft 不算
fn forget_gone(store: &Store, ext: &External, list: &DraftList, before: i64) {
    let Ok(open) = store.open_drafts() else { return };
    for d in open {
        if d.event_id > before || list.drafts.iter().any(|x| x.id == d.draft_id) {
            continue;
        }
        let same_mr = store
            .get(d.task_id)
            .ok()
            .flatten()
            .and_then(|t| t.ext)
            .is_some_and(|x| x.kind == "mr" && x.project_id == ext.project_id && x.iid == ext.iid);
        if same_mr {
            let _ = store.event(d.task_id, "uran", &format!("draft gone {}", d.draft_id));
        }
    }
}

/// `tasks.draft_publish`：送出 bot 在這個 MR 上、使用者看過的 draft note (先寫稽核)。
/// oberon 重新列出這個 MR 的 draft：有任何 id 不屬於這個 MR 就整批拒絕；只逐則送出這些 id
pub(super) fn draft_publish(
    ctx: &Context,
    store: &Store,
    link: &Oberon,
    mask: &Masker,
    actor: &Username,
    a: &DraftPublish,
) -> OpResult {
    let ext = mr_of(store, a.id)?;
    let ids = a.draft_ids.get();
    audit_first(
        ctx,
        "web",
        Some(actor),
        json!({"op": "tasks.draft_publish", "task_id": a.id.get(), "project_id": ext.project_id, "iid": ext.iid,
               "draft_ids": ids}),
    )?;
    let mut call = args(&ext, None);
    call["draft_ids"] = json!(ids);
    let v = link
        .call("draft_publish", call, oberon::COMMENT_TIMEOUT)
        .map_err(|e| mask.field(&e.0))?;
    let mut p: Published = serde_json::from_value(v).map_err(|e| format!("oberon returned an invalid result: {e}"))?;
    if p.total != ids.len() as u64 || p.published > p.total || (p.published < p.total) != p.failed.is_some() {
        return Err("oberon returned an invalid result".into());
    }
    // 送出的不再追蹤 (oberon 依序送出，失敗就停：前 `published` 個)，不必等下一次對齊
    if let Ok(open) = store.open_drafts() {
        for d in open {
            if ids.iter().take(p.published as usize).any(|i| *i == d.draft_id) {
                let _ = store.event(d.task_id, "uran", &format!("draft gone {}", d.draft_id));
            }
        }
    }
    // 中途失敗 (部分送出)：送出的數量與原因記在任務的事件，前端顯示 n／N 並提示重新載入
    p.failed = p.failed.as_deref().map(|f| mask.field(f));
    let event = match &p.failed {
        None => format!("drafts published {}", p.published),
        Some(f) => format!("drafts published {} of {} (stopped: {f})", p.published, p.total),
    };
    let _ = store.event(id_i64(a.id), &format!("web:{}", actor.as_str()), &event);
    to_value(p)
}

/// `tasks.draft_delete`：刪除 bot 在這個 MR 上的一則 draft note (oberon 確認 id 屬於這個 MR)
pub(super) fn draft_delete(
    ctx: &Context,
    store: &Store,
    link: &Oberon,
    mask: &Masker,
    actor: &Username,
    a: &DraftDelete,
) -> OpResult {
    let ext = mr_of(store, a.id)?;
    audit_first(
        ctx,
        "web",
        Some(actor),
        json!({"op": "tasks.draft_delete", "task_id": a.id.get(), "project_id": ext.project_id, "iid": ext.iid,
               "draft_id": a.draft_id.get()}),
    )?;
    let v = link
        .call(
            "draft_delete",
            args(&ext, Some(a.draft_id.get())),
            oberon::COMMENT_TIMEOUT,
        )
        .map_err(|e| mask.field(&e.0))?;
    if v["deleted"].as_u64() != Some(a.draft_id.get()) {
        return Err("oberon returned an invalid result".into());
    }
    link.forget_draft(a.draft_id.get());
    let _ = store.event(
        id_i64(a.id),
        &format!("web:{}", actor.as_str()),
        &format!("draft deleted {}", a.draft_id.get()),
    );
    Ok(json!({}))
}

/// 回覆的核准與它綁定的內容 (不是回覆的核准：錯誤)
fn reply_of(store: &Store, id: Id) -> Result<(Approval, ReplyDetail), String> {
    let ap = store
        .approval(id_i64(id))
        .map_err(internal)?
        .filter(|a| a.action == REPLY_ACTION)
        .ok_or_else(|| format!("approval {} is not a reply (or does not exist)", id.get()))?;
    let d: ReplyDetail = serde_json::from_str(&ap.detail).map_err(|_| "invalid reply record".to_string())?;
    Ok((ap, d))
}

/// `approvals.reply`：agent 提出的回覆 (markdown 原文，遮蔽秘密；前端以安全的設定渲染)
pub(super) fn reply_view(store: &Store, mask: &Masker, id: Id) -> OpResult {
    store.expire().map_err(internal)?;
    let (ap, d) = reply_of(store, id)?;
    to_value(ReplyView {
        id: ap.id as u64,
        task_id: ap.task_id as u64,
        agent: mask.field(&ap.agent),
        kind: d.kind.clone(),
        project: mask.field(&d.path),
        iid: d.iid,
        body: mask.editable(&d.body),
        sha256: d.sha256.clone(),
        status: mask.field(&ap.status),
        edited: d.edited_body.is_some(),
    })
}

/// 使用者自己送出的文字的檢查結果 ([`check_keys`])
#[derive(Debug)]
pub(super) enum KeyCheck {
    /// 可以送出；內容為使用者確認過的 key 形狀 (沒有時為空)，記在稽核
    Send(Vec<KeyHit>),
    /// 含 key 形狀、還沒確認 (或確認的是另一份內容)：不送出，回給前端列出位置
    Ask(KeyWarning),
}

/// 使用者自己在 WebUI 送出的文字 (`texts`：欄位與內容)：
/// - 已設定的秘密：一律拒絕，先於 key 形狀，不能以確認略過
/// - key 形狀：`confirm` 等於這份內容的 hash 時才能送出。hash 含 `target` (送到哪裡、哪種操作)，
///   改了內容或目標都要重新確認
///
/// 含 key 形狀時再讀一次目前的秘密 (可能剛設定)；有秘密讀不到時無法確認它不是已設定的，拒絕 (fail closed)
pub(super) fn check_keys(
    ctx: &Context,
    mask: &Masker,
    texts: &[(&str, &str)],
    target: &Value,
    confirm: Option<&Sha256Hex>,
) -> Result<KeyCheck, String> {
    let refused = |field: &str| Err(format!("the {field} contains a uran secret; remove it first"));
    if let Some((field, _)) = texts.iter().find(|(_, t)| mask.has_secret(t)) {
        return refused(field);
    }
    let all: Vec<KeyHit> = texts
        .iter()
        .flat_map(|(field, t)| {
            crate::sanitize::key_spots(t).into_iter().map(|s| KeyHit {
                field: field.to_string(),
                line: s.line,
                kind: s.kind.into(),
            })
        })
        .collect();
    if all.is_empty() {
        return Ok(KeyCheck::Send(all));
    }
    let unreadable = "a configured secret cannot be checked, so text that looks like a key is not sent; \
                      fix it with `uran secret set <name>`";
    let cfg = crate::config::Config::load_readonly(&ctx.home).map_err(|_| unreadable.to_string())?;
    let (now, failed) = super::daemon::known_secrets(&ctx.home, &cfg);
    if !failed.is_empty() {
        return Err(unreadable.into());
    }
    if let Some((field, _)) = texts.iter().find(|(_, t)| crate::sanitize::has_secret(t, &now)) {
        return refused(field);
    }
    let digest = crate::assets::sha256_hex(json!({"target": target, "texts": texts}).to_string().as_bytes());
    let total = all.len() as u64;
    let hits: Vec<KeyHit> = all.into_iter().take(MAX_KEY_HITS).collect();
    if confirm.is_some_and(|c| c.as_str() == digest) {
        return Ok(KeyCheck::Send(hits));
    }
    Ok(KeyCheck::Ask(KeyWarning {
        confirm: digest,
        hits,
        total,
    }))
}

/// 全文 (JSON 編碼後) 的上限：放得進控制通道的一行
const FULL_MAX: usize = 900 * 1024;

/// `approvals.text`：完整的摘要與要送出的全文 (純文字，前端不渲染)
pub(super) fn full_text(store: &Store, mask: &Masker, id: Id) -> OpResult {
    store.expire().map_err(internal)?;
    let ap = store
        .approval(id_i64(id))
        .map_err(internal)?
        .ok_or_else(|| format!("approval {} does not exist", id.get()))?;
    let text = store.approval_body(ap.id).map_err(internal)?;
    let v = to_value(ApprovalFull {
        id: ap.id as u64,
        status: mask.field(&ap.status),
        summary: mask.editable(&ap.summary),
        text: text.map(|t| mask.editable(&t)),
    })?;
    if v.to_string().len() > FULL_MAX {
        return Err(format!(
            "the text is too long to show here; run uran approval show {}",
            ap.id
        ));
    }
    Ok(v)
}

/// 回覆的核准 (`approvals.decide`) 的準備 (不寫入)
#[derive(Debug)]
pub(super) struct PreparedReply {
    /// 稽核的欄位：原文與發出內容的 SHA-256、是否編輯
    pub audit: Value,
    /// 準備時讀到的內部資料 (核准時比對：中間被改過就不核准)
    read: String,
    /// 核准時寫進核准的內容 (發出的內容與 SHA-256)；拒絕時為 `None`
    detail: Option<String>,
}

impl PreparedReply {
    /// 稽核寫入後呼叫：核准或拒絕，核准時在同一個 UPDATE 寫入發出的內容與 SHA-256
    /// (只在還在等待、內部資料與準備時相同時生效：稽核的 `final_sha256` 就是存入的內容)
    pub(super) fn decide(&self, store: &Store, mask: &Masker, id: Id, approve: bool) -> Result<(), String> {
        let detail = self.detail.as_deref().map(|d| (self.read.as_str(), d));
        store
            .decide_with_detail(id_i64(id), approve, detail)
            .map_err(|e| mask.field(&e.0))
    }
}

/// [`prepare_reply`] 的結果
#[derive(Debug)]
pub(super) enum Prepared {
    /// 不是回覆的核准
    Other,
    Ready(PreparedReply),
    /// 編輯的內容含 key 形狀，還沒確認：不核准
    Ask(KeyWarning),
}

/// 回覆的核准：決定發出的內容 (使用者編輯的或原文) 與它的 SHA-256。`text`、`confirm` 只能用在回覆的核准；
/// 含 uran 的秘密或遮蔽記號時拒絕。
/// key 形狀：使用者編輯過的內容算使用者自己送出的，確認後可發出 ([`check_keys`])；沒有編輯的是 agent 的內容，
/// 照 agent 的規則一律拒絕，不接受 `confirm`
pub(super) fn prepare_reply(ctx: &Context, store: &Store, mask: &Masker, a: &Decide) -> Result<Prepared, String> {
    let (id, approve, text) = (a.id, a.approve, a.text.as_ref());
    if a.confirm.is_some() && text.is_none() {
        return Err("confirm only applies to a reply you edited".into());
    }
    let ap = store
        .approval(id_i64(id))
        .map_err(internal)?
        .ok_or_else(|| format!("approval {} does not exist", id.get()))?;
    if ap.action != REPLY_ACTION {
        return match text {
            Some(_) => Err("text only applies to a reply approval".into()),
            None => Ok(Prepared::Other),
        };
    }
    let (cur, mut d) = reply_of(store, id)?;
    if !approve {
        if text.is_some() {
            return Err("text only applies when approving".into());
        }
        return Ok(Prepared::Ready(PreparedReply {
            audit: json!({"original_sha256": d.sha256}),
            read: cur.detail,
            detail: None,
        }));
    }
    let mut confirmed = Vec::new();
    let edited = match text {
        Some(t) if t.as_str() != d.body => {
            let t = t.as_str();
            // 顯示時遮蔽過的原文：送回的內容還帶著遮蔽記號就拒絕 (否則把 `[secret]`、`�` 發出去)
            mask.check_edit(&d.body, t)?;
            if mask.editable(t) != t {
                return Err("the reply contains a uran secret or hidden characters".into());
            }
            let target = json!({"approval": id.get(), "original_sha256": d.sha256});
            match check_keys(ctx, mask, &[("reply", t)], &target, a.confirm.as_ref())? {
                KeyCheck::Ask(w) => return Ok(Prepared::Ask(w)),
                KeyCheck::Send(hits) => confirmed = hits,
            }
            Some(t.to_string())
        }
        _ if a.confirm.is_some() => return Err("confirm only applies to a reply you edited".into()),
        _ => None,
    };
    d.key_shapes_confirmed = !confirmed.is_empty();
    d.final_sha256 = Some(crate::assets::sha256_hex(
        edited.as_deref().unwrap_or(&d.body).as_bytes(),
    ));
    d.edited_body = edited;
    let mut fields =
        json!({"original_sha256": d.sha256, "final_sha256": d.final_sha256, "edited": d.edited_body.is_some()});
    if !confirmed.is_empty() {
        fields["key_shapes_confirmed"] = json!(confirmed);
    }
    let detail = serde_json::to_string(&d).map_err(|e| e.to_string())?;
    Ok(Prepared::Ready(PreparedReply {
        audit: fields,
        read: cur.detail,
        detail: Some(detail),
    }))
}

/// daemon 的 oberon 連線 (GitLab 沒有啟用或沒有 token 時錯誤)
pub(super) fn link() -> Result<Arc<Oberon>, String> {
    super::gitlab_src::web_link().map_err(|e| e.0)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use uran_web_proto::review::ReplyText;

    use super::*;
    use crate::config::Config;

    fn ctx() -> (tempfile::TempDir, Context) {
        let tmp = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open_at(&tmp.path().join("uran")).unwrap();
        (tmp, Context::for_test(home, Config::default()))
    }

    fn id(n: u64) -> Id {
        serde_json::from_value(json!(n)).unwrap()
    }

    fn actor() -> Username {
        serde_json::from_value(json!("admin")).unwrap()
    }

    fn external(store: &Store, kind: &str, project_id: u64, iid: u64) -> i64 {
        let ext = External {
            kind: kind.into(),
            project_id,
            iid,
            note_id: Some(5),
            author: "alice".into(),
            web_url: "https://gitlab.example/g/p".into(),
            path: "g/p".into(),
            creator: "alice".into(),
        };
        store
            .add_external("t", "", "gitlab", &format!("{kind}-{project_id}-{iid}"), &ext, false)
            .unwrap()
            .0
    }

    /// 假的 oberon：MR 7!3 上有 draft 11、12，其他 MR 沒有；記錄請求
    fn fake(calls: Arc<Mutex<Vec<(String, Value)>>>) -> Arc<Oberon> {
        Oberon::fake(move |op, a| {
            calls.lock().unwrap().push((op.to_string(), a.clone()));
            let ours = a["project_id"] == 7 && a["iid"] == 3;
            match op {
                "drafts" if ours => Ok(json!({"total": 2, "drafts": [
                    {"id": 11, "note": "LGTM topsecretvalue", "truncated": false, "path": null, "line": null, "reply": false},
                    {"id": 12, "note": "nit", "truncated": false, "path": "src/a.rs", "line": 4, "reply": false}]})),
                "drafts" => Ok(json!({"total": 0, "drafts": []})),
                "comment" => Ok(json!({"draft_id": 11})),
                "draft_publish" if ours => {
                    let ids = a["draft_ids"].as_array().cloned().unwrap_or_default();
                    if ids.iter().all(|i| *i == 11 || *i == 12) {
                        Ok(json!({"published": ids.len(), "total": ids.len()}))
                    } else {
                        Err("draft note 99 is not on this merge request (nothing was published)".into())
                    }
                }
                "draft_delete" if ours && (a["draft_id"] == 11 || a["draft_id"] == 12) => {
                    Ok(json!({"deleted": a["draft_id"]}))
                }
                _ => Err("no such draft note on this merge request".into()),
            }
        })
    }

    /// 沒有確認的核准；要確認的當作錯誤
    fn prepare(
        c: &Context,
        s: &Store,
        m: &Masker,
        id: Id,
        approve: bool,
        text: Option<&ReplyText>,
    ) -> Result<Option<PreparedReply>, String> {
        match prepare_reply(c, s, m, &decide(id, approve, text, None))? {
            Prepared::Other => Ok(None),
            Prepared::Ready(r) => Ok(Some(r)),
            Prepared::Ask(w) => Err(format!("ask {w:?}")),
        }
    }

    fn decide(id: Id, approve: bool, text: Option<&ReplyText>, confirm: Option<&str>) -> Decide {
        Decide {
            id,
            approve,
            text: text.cloned(),
            confirm: confirm.map(|c| Sha256Hex::parse(c).unwrap()),
        }
    }

    fn masker() -> Masker {
        Masker::new(&["topsecretvalue".into()])
    }

    #[test]
    fn drafts_are_listed_masked_and_bound_to_the_task_mr() {
        let (_t, c) = ctx();
        let s = Store::open(&c.home).unwrap();
        let mr = external(&s, "mr", 7, 3) as u64;
        let calls = Arc::new(Mutex::new(Vec::new()));
        let link = fake(calls.clone());
        let v = drafts(&s, &link, &masker(), id(mr)).unwrap();
        assert_eq!(v["total"], 2);
        assert!(!v.to_string().contains("topsecretvalue"));
        assert_eq!(v["drafts"][1]["path"], "src/a.rs");
        // project 與 iid 取自任務
        assert_eq!(calls.lock().unwrap()[0].1, json!({"project_id": 7, "iid": 3}));
    }

    /// 每則 draft 標上建立它的任務與那個任務是否已結束 (取消、被取代)；不知道來源的不標。
    /// 清單完整時，追蹤中但這個 MR 上已不存在的 draft 不再追蹤 (鈴鐺消失)；別的 MR 的不受影響
    #[test]
    fn drafts_are_marked_with_their_task() {
        let (_t, c) = ctx();
        let s = Store::open(&c.home).unwrap();
        let ext = |iid| External {
            kind: "mr".into(),
            project_id: 7,
            iid,
            note_id: None,
            author: "alice".into(),
            web_url: String::new(),
            path: "g/p".into(),
            creator: "alice".into(),
        };
        // 同一個 MR 的舊任務 (被新的 commit 取代) 與目前的任務
        let old = s.add_external("t", "", "gitlab", "old", &ext(3), false).unwrap().0;
        let cur = s.add_external("t", "", "gitlab", "cur", &ext(3), false).unwrap().0;
        let elsewhere = s.add_external("t", "", "gitlab", "other", &ext(4), false).unwrap().0;
        s.event(old, "main", &crate::tasks::draft_created("comment", 11))
            .unwrap();
        s.close(old, "gitlab", "superseded by a new commit").unwrap();
        s.event(cur, "main", &crate::tasks::draft_created("comment", 13))
            .unwrap();
        s.event(elsewhere, "main", &crate::tasks::draft_created("comment", 20))
            .unwrap();
        let link = fake(Arc::new(Mutex::new(Vec::new())));
        let v = drafts(&s, &link, &masker(), id(cur as u64)).unwrap();
        assert_eq!(
            (
                &v["drafts"][0]["id"],
                &v["drafts"][0]["task_id"],
                &v["drafts"][0]["task_ended"]
            ),
            (&json!(11), &json!(old), &json!(true))
        );
        // 12：不知道來源 (例如 comment_on 或在 GitLab 上建立)
        assert_eq!(
            (&v["drafts"][1]["task_id"], &v["drafts"][1]["task_ended"]),
            (&Value::Null, &json!(false))
        );
        // 13 已不在 GitLab 上 (送出或刪除了)：不再追蹤；別的 MR 的 20 照舊
        let open: Vec<u64> = s.open_drafts().unwrap().iter().map(|d| d.draft_id).collect();
        assert_eq!(open, [11, 20]);
    }

    /// race：向 oberon 取清單期間 agent 新建的 draft (已記錄建立事件、不在這次的清單裡) 不記為 gone；
    /// 取清單前就追蹤、清單裡沒有的照樣記為 gone
    #[test]
    fn drafts_created_while_listing_are_not_forgotten() {
        let (_t, c) = ctx();
        let s = Store::open(&c.home).unwrap();
        let mr = external(&s, "mr", 7, 3);
        s.event(mr, "main", &crate::tasks::draft_created("comment", 13))
            .unwrap();
        let home = c.home.clone();
        // 假的 oberon：回清單前，agent 在同一個 MR 上建立 draft 14 (另一條連線寫入)
        let link = Oberon::fake(move |op, _| {
            assert_eq!(op, "drafts");
            let other = Store::open(&home).unwrap();
            other
                .event(mr, "main", &crate::tasks::draft_created("comment", 14))
                .unwrap();
            Ok(json!({"total": 0, "drafts": []}))
        });
        drafts(&s, &link, &masker(), id(mr as u64)).unwrap();
        let open: Vec<u64> = s.open_drafts().unwrap().iter().map(|d| d.draft_id).collect();
        assert_eq!(open, [14]);
    }

    fn open_ids(s: &Store) -> Vec<u64> {
        s.open_drafts().unwrap().iter().map(|d| d.draft_id).collect()
    }

    /// 定期對齊：直接在 GitLab 送出或刪除的 draft 不必打開面板就不再追蹤；還在的、讀不到的 MR、
    /// 範圍外或排除的專案維持原樣；每個 MR 只查一次，沒有追蹤中的 draft 或 GitLab 停用時不查
    #[test]
    fn drafts_handled_in_gitlab_are_forgotten_by_the_periodic_sync() {
        let (_t, c) = ctx();
        let s = Store::open(&c.home).unwrap();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let seen = calls.clone();
        let link = Oberon::fake(move |op, a| {
            assert_eq!(op, "drafts");
            let iid = a["iid"].as_u64().unwrap();
            seen.lock().unwrap().push((a["project_id"].as_u64().unwrap(), iid));
            match iid {
                3 => Ok(json!({"total": 1, "drafts": [
                    {"id": 11, "note": "x", "truncated": false, "path": null, "line": null, "reply": false}]})),
                4 => Err("GET /projects/7: HTTP 502".into()),
                // 清單不完整 (超過顯示上限)
                6 => Ok(json!({"total": 21, "drafts": []})),
                _ => Ok(json!({"total": 0, "drafts": []})),
            }
        });
        let mut cfg = GitlabConfig {
            enabled: true,
            projects: vec![crate::config::ProjectRef::Id(7), crate::config::ProjectRef::Id(8)],
            ..Default::default()
        };
        assert!(sync_drafts(&s, &cfg, &link).unwrap().is_empty());
        assert!(calls.lock().unwrap().is_empty(), "nothing tracked, nothing asked");
        for (iid, ids) in [(3, vec![11, 12]), (4, vec![20]), (5, vec![30, 31]), (6, vec![40])] {
            let t = external(&s, "mr", 7, iid);
            for id in ids {
                s.event(t, "main", &crate::tasks::draft_created("comment", id)).unwrap();
            }
        }
        let other = external(&s, "mr", 8, 5);
        s.event(other, "main", &crate::tasks::draft_created("comment", 50))
            .unwrap();
        cfg.exclude.projects = vec![crate::config::ProjectRef::Id(8)];

        cfg.enabled = false;
        assert!(sync_drafts(&s, &cfg, &link).unwrap().is_empty());
        assert!(calls.lock().unwrap().is_empty(), "disabled");
        cfg.enabled = true;
        let errors = sync_drafts(&s, &cfg, &link).unwrap();
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].starts_with("project 7 !4: "), "{errors:?}");
        assert_eq!(*calls.lock().unwrap(), [(7, 3), (7, 4), (7, 5), (7, 6)]);
        assert_eq!(open_ids(&s), [11, 20, 40, 50]);
        // 縮小範圍 (沒有加入排除) 也立即不再查
        cfg.exclude.projects.clear();
        cfg.projects.pop();
        calls.lock().unwrap().clear();
        sync_drafts(&s, &cfg, &link).unwrap();
        assert!(!calls.lock().unwrap().contains(&(8, 5)));
    }

    /// 在 WebUI 送出後立即不再追蹤；中途失敗時只有送出的那幾則
    #[test]
    fn published_drafts_are_no_longer_tracked() {
        let (_t, c) = ctx();
        let s = Store::open(&c.home).unwrap();
        let mr = external(&s, "mr", 7, 3);
        for id in [11, 12, 13] {
            s.event(mr, "main", &crate::tasks::draft_created("comment", id))
                .unwrap();
        }
        let link = Oberon::fake(|_, a| match a["draft_ids"].as_array().unwrap().len() {
            1 => Ok(json!({"published": 1, "total": 1})),
            _ => Ok(json!({"published": 1, "total": 2, "failed": "HTTP 502"})),
        });
        draft_publish(&c, &s, &link, &masker(), &actor(), &publish(mr as u64, &[11])).unwrap();
        assert_eq!(open_ids(&s), [12, 13]);
        draft_publish(&c, &s, &link, &masker(), &actor(), &publish(mr as u64, &[13, 12])).unwrap();
        assert_eq!(open_ids(&s), [12]);
    }

    /// 繞過：Issue 任務、一般任務、不存在的任務不呼叫 oberon
    #[test]
    fn drafts_only_apply_to_mr_tasks() {
        let (_t, c) = ctx();
        let s = Store::open(&c.home).unwrap();
        let issue = external(&s, "issue", 7, 3) as u64;
        let repo = external(&s, "repo", 7, 3) as u64;
        let plain = s.add("x", "y", "user").unwrap() as u64;
        let calls = Arc::new(Mutex::new(Vec::new()));
        let link = fake(calls.clone());
        let m = masker();
        for t in [issue, repo, plain, 999] {
            assert!(drafts(&s, &link, &m, id(t)).is_err(), "{t}");
            assert!(
                draft_publish(&c, &s, &link, &m, &actor(), &publish(t, &[11])).is_err(),
                "{t}"
            );
            let a = DraftDelete {
                id: id(t),
                draft_id: id(11),
            };
            assert!(draft_delete(&c, &s, &link, &m, &actor(), &a).is_err(), "{t}");
        }
        assert!(calls.lock().unwrap().is_empty());
    }

    /// 繞過：其他 MR 的 draft id、另一個任務的 MR 的 id 都由 oberon 以這個 MR 的清單拒絕
    #[test]
    fn draft_delete_is_bound_to_the_task_mr() {
        let (_t, c) = ctx();
        let s = Store::open(&c.home).unwrap();
        let mr = external(&s, "mr", 7, 3) as u64;
        let other = external(&s, "mr", 7, 4) as u64;
        let calls = Arc::new(Mutex::new(Vec::new()));
        let link = fake(calls.clone());
        let m = masker();
        let del = |t: u64, d: u64| {
            draft_delete(
                &c,
                &s,
                &link,
                &m,
                &actor(),
                &DraftDelete {
                    id: id(t),
                    draft_id: id(d),
                },
            )
        };
        assert!(del(mr, 11).is_ok());
        assert!(del(mr, 99).is_err());
        // 刪除後不再當成重送：agent 同樣的留言可以再建立一則
        let posted = |link: &Oberon| link.recorded("comment", &json!({}), "").is_some();
        link.call("comment", json!({}), oberon::COMMENT_TIMEOUT).unwrap();
        assert!(posted(&link));
        assert!(del(mr, 11).is_ok());
        assert!(!posted(&link));
        calls.lock().unwrap().drain(2..);
        // 11 屬於 7!3：從 7!4 的任務刪除不行
        assert!(del(other, 11).is_err());
        let sent: Vec<Value> = calls.lock().unwrap().iter().map(|(_, a)| a.clone()).collect();
        assert_eq!(sent[2], json!({"project_id": 7, "iid": 4, "draft_id": 11}));
        let audit = std::fs::read_dir(c.home.path(crate::audit::HOST_DIR))
            .unwrap()
            .flatten()
            .map(|e| std::fs::read_to_string(e.path()).unwrap())
            .collect::<String>();
        assert!(audit.contains("tasks.draft_delete"), "{audit}");
        assert_eq!(
            draft_publish(&c, &s, &link, &m, &actor(), &publish(mr, &[12])).unwrap()["published"],
            1
        );
        assert!(draft_publish(&c, &s, &link, &m, &actor(), &publish(other, &[11])).is_err());
    }

    fn publish(task: u64, ids: &[u64]) -> DraftPublish {
        serde_json::from_value(json!({"id": task, "draft_ids": ids})).unwrap()
    }

    /// 送出：只把看過的 id 交給 oberon (project、iid 取自任務)；oberon 拒絕 (不屬於這個 MR) 就是錯誤；
    /// oberon 回報送出的數量多於要求的：拒絕 (不轉給前端)
    #[test]
    fn draft_publish_sends_only_the_listed_ids() {
        let (_t, c) = ctx();
        let s = Store::open(&c.home).unwrap();
        let mr = external(&s, "mr", 7, 3) as u64;
        let calls = Arc::new(Mutex::new(Vec::new()));
        let link = fake(calls.clone());
        let m = masker();
        let v = draft_publish(&c, &s, &link, &m, &actor(), &publish(mr, &[12, 11])).unwrap();
        assert_eq!(v, json!({"published": 2, "total": 2}));
        assert_eq!(
            calls.lock().unwrap()[0],
            (
                "draft_publish".to_string(),
                json!({"project_id": 7, "iid": 3, "draft_ids": [12, 11]})
            )
        );
        assert!(draft_publish(&c, &s, &link, &m, &actor(), &publish(mr, &[11, 99])).is_err());
        // 繞過：送出的數量多於要求、總數不符、少了卻沒有原因、全部送出卻有原因
        for liar in [
            json!({"published": 5, "total": 1}),
            json!({"published": 5}),
            json!({"published": 1, "total": 2}),
            json!({"published": 0, "total": 1}),
            json!({"published": 1, "total": 1, "failed": "x"}),
        ] {
            let l = liar.clone();
            let link = Oberon::fake(move |_, _| Ok(l.clone()));
            assert!(
                draft_publish(&c, &s, &link, &m, &actor(), &publish(mr, &[11])).is_err(),
                "{liar}"
            );
        }
        let audit = std::fs::read_dir(c.home.path(crate::audit::HOST_DIR))
            .unwrap()
            .flatten()
            .map(|e| std::fs::read_to_string(e.path()).unwrap())
            .collect::<String>();
        assert!(audit.contains(r#""draft_ids":[12,11]"#), "{audit}");
    }

    /// 部分送出：結果含送出的數量與原因 (遮蔽秘密)，任務事件記 `drafts published n of N`
    #[test]
    fn partially_published_drafts_are_reported() {
        let (_t, c) = ctx();
        let s = Store::open(&c.home).unwrap();
        let mr = external(&s, "mr", 7, 3) as u64;
        let link = Oberon::fake(|_, _| {
            Ok(json!({"published": 1, "total": 2,
                "failed": "PUT /projects/7/merge_requests/3/draft_notes/12/publish: HTTP 502 (temporary, not retried: may have been applied) topsecretvalue"}))
        });
        let v = draft_publish(&c, &s, &link, &masker(), &actor(), &publish(mr, &[11, 12])).unwrap();
        assert_eq!((v["published"].as_u64(), v["total"].as_u64()), (Some(1), Some(2)));
        let failed = v["failed"].as_str().unwrap();
        assert!(
            failed.contains("may have been applied") && !failed.contains("topsecretvalue"),
            "{failed}"
        );
        let events: Vec<String> = s.task_events(mr as i64, 10).unwrap().into_iter().map(|e| e.2).collect();
        assert!(
            events
                .iter()
                .any(|e| e.starts_with("drafts published 1 of 2 (stopped: ")),
            "{events:?}"
        );
    }

    /// oberon 的結果多了欄位：拒絕 (不轉給前端)
    #[test]
    fn unexpected_oberon_results_are_refused() {
        let (_t, c) = ctx();
        let s = Store::open(&c.home).unwrap();
        let mr = external(&s, "mr", 7, 3) as u64;
        let link = Oberon::fake(|_, _| {
            Ok(
                json!({"total": 1, "drafts": [{"id": 1, "note": "<b>", "truncated": false, "path": null,
                "line": null, "reply": false, "html": "<script>"}]}),
            )
        });
        assert!(drafts(&s, &link, &masker(), id(mr)).is_err());
    }

    fn propose(s: &Store, task: i64, body: &str) -> i64 {
        let d = ReplyDetail {
            kind: "issue".into(),
            project_id: 7,
            iid: 3,
            path: "g/p".into(),
            note_id: Some(5),
            body: body.into(),
            sha256: crate::assets::sha256_hex(body.as_bytes()),
            edited_body: None,
            final_sha256: None,
            key_shapes_confirmed: false,
        };
        s.request_approval(
            task,
            "a1",
            REPLY_ACTION,
            body,
            "reply",
            &serde_json::to_string(&d).unwrap(),
        )
        .unwrap()
    }

    fn text(s: &str) -> ReplyText {
        serde_json::from_value(json!(s)).unwrap()
    }

    /// 編輯過的回覆含 key 形狀：確認後才核准，確認綁定這個核准與內容。
    /// 繞過：沒有編輯的 (agent 的內容)、拒絕時、別的核准、改過的內容都不能用；已設定的秘密照擋
    #[test]
    fn edited_replies_with_key_shapes_need_a_confirmation() {
        let (_t, c) = ctx();
        let s = Store::open(&c.home).unwrap();
        let task = external(&s, "issue", 7, 3);
        let m = masker();
        let key = "ghp_a1B2c3D4e5F6g7H8i9J0k1L2m3N4o5P6";
        let ap = id(propose(&s, task, "hello") as u64);
        let other = id(propose(&s, task, "hello2") as u64);
        let mine = text(&format!("hello\n{key}"));
        let run = |ap, approve, t: Option<&ReplyText>, confirm: Option<&str>| {
            prepare_reply(&c, &s, &m, &decide(ap, approve, t, confirm))
        };
        let ask = |ap, t: &ReplyText, confirm: Option<&str>| match run(ap, true, Some(t), confirm).unwrap() {
            Prepared::Ask(w) => w,
            r => panic!("{r:?}"),
        };
        let w = ask(ap, &mine, None);
        assert_eq!(
            (w.hits[0].field.as_str(), w.hits[0].line, w.hits[0].kind.as_str()),
            ("reply", 2, "ghp_")
        );
        assert!(!format!("{w:?}").contains("a1B2c3"));
        // 別的核准、改過的內容：重新確認
        ask(other, &mine, Some(&w.confirm));
        ask(ap, &text(&format!("hello \n{key}")), Some(&w.confirm));
        // 原文、送回一樣的內容、拒絕：不接受確認
        assert!(run(ap, true, None, Some(&w.confirm)).is_err());
        assert!(run(ap, true, Some(&text("hello")), Some(&w.confirm)).is_err());
        assert!(run(ap, false, None, Some(&w.confirm)).is_err());
        assert!(
            run(
                ap,
                true,
                Some(&text(&format!("{key} topsecretvalue"))),
                Some(&w.confirm)
            )
            .is_err()
        );
        assert_eq!(s.approval(ap.get() as i64).unwrap().unwrap().status, "pending");
        // 確認：核准，記在稽核與核准的內容
        let Prepared::Ready(p) = run(ap, true, Some(&mine), Some(&w.confirm)).unwrap() else {
            panic!("confirmed")
        };
        assert_eq!(p.audit["key_shapes_confirmed"][0]["line"], 2);
        assert!(!p.audit.to_string().contains("a1B2c3"));
        p.decide(&s, &m, ap, true).unwrap();
        assert!(reply_of(&s, ap).unwrap().1.key_shapes_confirmed);
        // 沒有 key 形狀的編輯不標示
        let Prepared::Ready(p) = run(other, true, Some(&text("fine")), None).unwrap() else {
            panic!("ready")
        };
        assert!(p.audit.get("key_shapes_confirmed").is_none());
    }

    #[test]
    fn reply_edits_are_bound_by_hash() {
        let (_t, c) = ctx();
        let s = Store::open(&c.home).unwrap();
        let task = external(&s, "issue", 7, 3);
        let m = masker();
        // 原文：沒有編輯
        let ap = propose(&s, task, "hello");
        let f = prepare(&c, &s, &m, id(ap as u64), true, None).unwrap().unwrap().audit;
        assert_eq!(f["edited"], false);
        assert_eq!(f["final_sha256"], crate::assets::sha256_hex(b"hello"));
        // 送回相同的內容：不算編輯
        let f = prepare(&c, &s, &m, id(ap as u64), true, Some(&text("hello")))
            .unwrap()
            .unwrap()
            .audit;
        assert_eq!(f["edited"], false);
        // 編輯
        let p = prepare(&c, &s, &m, id(ap as u64), true, Some(&text("hi **there**")))
            .unwrap()
            .unwrap();
        let f = &p.audit;
        assert_eq!(f["edited"], true);
        assert_eq!(f["original_sha256"], crate::assets::sha256_hex(b"hello"));
        assert_eq!(f["final_sha256"], crate::assets::sha256_hex(b"hi **there**"));
        // 準備時不寫入 (稽核寫入後，核准時一起寫進核准)
        assert_eq!(reply_of(&s, id(ap as u64)).unwrap().1.edited_body, None);
        p.decide(&s, &m, id(ap as u64), true).unwrap();
        let (a, d) = reply_of(&s, id(ap as u64)).unwrap();
        assert_eq!(a.status, "approved");
        assert_eq!(d.final_body(), "hi **there**");
        // 稽核的 final_sha256 就是存入的內容
        assert_eq!(Some(f["final_sha256"].as_str().unwrap()), d.final_sha256.as_deref());
        assert_eq!(
            d.final_sha256.unwrap(),
            crate::assets::sha256_hex(d.edited_body.unwrap().as_bytes())
        );
        let v = reply_view(&s, &m, id(ap as u64)).unwrap();
        assert_eq!(v["body"], "hello");
        assert_eq!(v["edited"], true);
        // 已決定：再核准 (另一個編輯) 不生效
        assert!(p.decide(&s, &m, id(ap as u64), true).is_err());
    }

    /// 競態：WebUI 準備了編輯後，CLI 先核准 (發出原提案；WebUI 的編輯不會寫入)；兩個 WebUI 分頁各自編輯，
    /// 只有先核准的生效，另一個的內容不會蓋掉它 (稽核的內容就是存入的內容)
    #[test]
    fn reply_decisions_are_atomic() {
        let (_t, c) = ctx();
        let s = Store::open(&c.home).unwrap();
        let task = external(&s, "issue", 7, 3);
        let m = masker();
        let ap = propose(&s, task, "original");
        let web = prepare(&c, &s, &m, id(ap as u64), true, Some(&text("edited in the WebUI")))
            .unwrap()
            .unwrap();
        // CLI：uran approval approve
        s.decide(ap, true).unwrap();
        assert!(web.decide(&s, &m, id(ap as u64), true).is_err());
        let (a, d) = reply_of(&s, id(ap as u64)).unwrap();
        assert_eq!(a.status, "approved");
        assert_eq!((&d.edited_body, &d.final_sha256), (&None, &None));
        assert_eq!(d.final_body(), "original");

        let ap = propose(&s, task, "second");
        let one = prepare(&c, &s, &m, id(ap as u64), true, Some(&text("tab one")))
            .unwrap()
            .unwrap();
        let two = prepare(&c, &s, &m, id(ap as u64), true, Some(&text("tab two")))
            .unwrap()
            .unwrap();
        two.decide(&s, &m, id(ap as u64), true).unwrap();
        assert!(one.decide(&s, &m, id(ap as u64), true).is_err());
        let (_, d) = reply_of(&s, id(ap as u64)).unwrap();
        assert_eq!(d.final_body(), "tab two");
        assert_eq!(
            d.final_sha256.as_deref(),
            two.audit["final_sha256"].as_str(),
            "audit matches the stored content"
        );
        // 拒絕的準備不改內容
        let ap = propose(&s, task, "third");
        let no = prepare(&c, &s, &m, id(ap as u64), false, None).unwrap().unwrap();
        no.decide(&s, &m, id(ap as u64), false).unwrap();
        let (a, d) = reply_of(&s, id(ap as u64)).unwrap();
        assert_eq!((a.status.as_str(), d.edited_body), ("denied", None));
    }

    /// 繞過：拒絕時帶內容、非回覆的核准帶內容、秘密、遮蔽記號
    #[test]
    fn reply_text_is_refused_where_it_does_not_apply() {
        let (_t, c) = ctx();
        let s = Store::open(&c.home).unwrap();
        let task = external(&s, "issue", 7, 3);
        let m = masker();
        let ap = id(propose(&s, task, "token topsecretvalue here") as u64);
        assert!(prepare(&c, &s, &m, ap, false, Some(&text("x"))).is_err());
        assert!(prepare(&c, &s, &m, ap, true, Some(&text("leak topsecretvalue"))).is_err());
        // 顯示的是遮蔽後的原文：照抄回來不可發出 `[secret]`
        let shown = reply_view(&s, &m, ap).unwrap()["body"].as_str().unwrap().to_string();
        assert!(prepare(&c, &s, &m, ap, true, Some(&text(&format!("{shown}!")))).is_err());
        let other = id(s.request_approval(task, "a1", "ask", "h2", "x", "").unwrap() as u64);
        assert!(prepare(&c, &s, &m, other, true, Some(&text("x"))).is_err());
        assert!(prepare(&c, &s, &m, other, true, None).unwrap().is_none());
        assert!(reply_view(&s, &m, other).is_err());
        assert!(reply_view(&s, &m, id(9999)).is_err());
    }
}
