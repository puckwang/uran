//! Agent 交給使用者看的 Artifact (`docs/web/artifacts.md`)：`artifacts`、`artifact_versions` 表，是 [`Store`] 的子模組。

use rusqlite::{OptionalExtension, params};

use super::Store;
use crate::error::{Error, Result};
use crate::time;

/// 每份保留的版本、每段對話的份數、全部的上限 (bytes)
pub const MAX_VERSIONS: i64 = 20;
pub const MAX_PER_CHAT: i64 = 50;
pub const MAX_TOTAL: u64 = 1024 * 1024 * 1024;
/// 放不下的訊息開頭，用來分辨原因
pub const MANY: &str = "this chat already has";
pub const FULL: &str = "the artifact area is full";

/// 交出的一版
pub struct New<'a> {
    pub chat: &'a str,
    pub path: &'a str,
    pub name: &'a str,
    /// 沒有時沿用上一版的；第一版用 `label`，也沒有時用檔名
    pub title: Option<&'a str>,
    /// 連結的文字
    pub label: Option<&'a str>,
    pub bytes: u64,
    pub sha256: &'a str,
    /// 要你選的；`None` 時不動原本的，空的清單是不用選
    pub options: Option<&'a Options>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Options {
    pub list: Vec<String>,
    pub recommended: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Added {
    pub id: String,
    pub version: u64,
    pub title: String,
    /// 內容與最新版不同，要寫檔
    pub changed: bool,
    /// 讓出空間而刪除的 (id、版本)：呼叫端刪檔
    pub gone: Vec<(String, u64)>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Artifact {
    pub id: String,
    pub title: String,
    pub name: String,
    pub chat: String,
    pub chat_title: String,
    pub agent: String,
    /// 做出它的是 Thread 時，主對話的 id
    pub main: Option<String>,
    pub updated_ms: i64,
    pub options: Options,
    /// 還沒選
    pub waiting: bool,
    pub answer: Option<String>,
    /// 由新到舊
    pub versions: Vec<Version>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Version {
    pub version: u64,
    pub bytes: u64,
    pub created_ms: i64,
}

fn int(v: i64) -> u64 {
    v.max(0) as u64
}

impl Store {
    /// 登記一版；`id` 是第一次交出時用的編號。內容與最新版相同時不另存
    pub fn artifact_add(&self, id: &str, a: &New, max_total: u64) -> Result<Added> {
        self.immediate(|| {
            let now = time::now_ms();
            let old: Option<(String, String)> = self
                .conn
                .query_row(
                    "SELECT id, title FROM artifacts WHERE chat = ?1 AND path = ?2",
                    [a.chat, a.path],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(|e| self.db(e))?;
            let title = a
                .title
                .map(str::to_string)
                .or_else(|| old.as_ref().map(|o| o.1.clone()))
                .unwrap_or_else(|| a.label.unwrap_or(a.name).to_string());
            let latest: Option<(i64, String)> = match &old {
                None => None,
                Some((id, _)) => self
                    .conn
                    .query_row(
                        "SELECT version, sha256 FROM artifact_versions WHERE artifact = ?1 ORDER BY version DESC LIMIT 1",
                        [id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()
                    .map_err(|e| self.db(e))?,
            };
            let id = old.as_ref().map_or(id, |o| o.0.as_str()).to_string();
            if old.is_none() {
                let count = "SELECT COUNT(*) FROM artifacts WHERE chat = ?1";
                let n: i64 = self
                    .conn
                    .query_row(count, [a.chat], |r| r.get(0))
                    .map_err(|e| self.db(e))?;
                if n >= MAX_PER_CHAT {
                    return Err(Error::new(format!(
                        "{MANY} {MAX_PER_CHAT} artifacts; write to a file you showed before to add a version to it"
                    )));
                }
            }
            self.conn
                .execute(
                    "INSERT INTO artifacts (id, chat, path, name, title, updated_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                     ON CONFLICT (id) DO UPDATE SET title = excluded.title, updated_ms = excluded.updated_ms",
                    params![id, a.chat, a.path, a.name, title, now],
                )
                .map_err(|e| self.db(e))?;
            if let Some(o) = a.options {
                let list = serde_json::to_string(&o.list).map_err(|e| Error::new(e.to_string()))?;
                self.conn
                    .execute(
                        "UPDATE artifacts SET options = ?2, recommended = ?3, waiting = ?4, answer = NULL WHERE id = ?1",
                        params![id, list, o.recommended, !o.list.is_empty()],
                    )
                    .map_err(|e| self.db(e))?;
            }
            if let Some((v, sha)) = &latest
                && sha == a.sha256
            {
                return Ok(Added {
                    id,
                    version: int(*v),
                    title,
                    changed: false,
                    gone: Vec::new(),
                });
            }
            let version = latest.map_or(0, |l| l.0) + 1;
            self.conn
                .execute(
                    "INSERT INTO artifact_versions (artifact, version, bytes, sha256, created_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![id, version, a.bytes as i64, a.sha256, now],
                )
                .map_err(|e| self.db(e))?;
            let mut gone = self.artifact_versions_where("v.artifact = ?1 AND v.version <= ?2", params![
                id,
                version - MAX_VERSIONS
            ])?;
            let total: i64 = self
                .conn
                .query_row("SELECT COALESCE(SUM(bytes), 0) FROM artifact_versions", [], |r| r.get(0))
                .map_err(|e| self.db(e))?;
            let mut used = int(total) - gone.iter().map(|g| g.2).sum::<u64>();
            if used > max_total {
                // 只刪已封存對話的，最久沒更新的先刪
                for g in self.artifact_versions_where(
                    "a.chat != ?1 AND a.chat IN (SELECT id FROM chats WHERE state = 'closed')
                     ORDER BY a.updated_ms, a.id, v.version",
                    [a.chat],
                )? {
                    if used <= max_total {
                        break;
                    }
                    used -= g.2;
                    gone.push(g);
                }
            }
            if used > max_total {
                return Err(Error::new(format!(
                    "{FULL} ({} MiB); artifacts are deleted with their chat, so the user can archive chats they no longer need",
                    max_total / (1024 * 1024)
                )));
            }
            for (id, v, _) in &gone {
                self.artifact_drop(id, *v)?;
            }
            Ok(Added {
                id,
                version: int(version),
                title,
                changed: true,
                gone: gone.into_iter().map(|(id, v, _)| (id, v)).collect(),
            })
        })
    }

    /// 刪除一版；沒有其他版本時整份刪除
    pub fn artifact_drop(&self, id: &str, version: u64) -> Result<()> {
        self.conn
            .execute(
                "DELETE FROM artifact_versions WHERE artifact = ?1 AND version = ?2",
                params![id, version as i64],
            )
            .and_then(|_| {
                self.conn.execute(
                    "DELETE FROM artifacts WHERE id = ?1 AND id NOT IN (SELECT artifact FROM artifact_versions)",
                    [id],
                )
            })
            .map(drop)
            .map_err(|e| self.db(e))
    }

    pub fn artifact_exists(&self, id: &str, version: u64) -> Result<bool> {
        self.conn
            .query_row(
                "SELECT 1 FROM artifact_versions WHERE artifact = ?1 AND version = ?2",
                params![id, version as i64],
                |_| Ok(()),
            )
            .optional()
            .map(|r| r.is_some())
            .map_err(|e| self.db(e))
    }

    /// 一份；沒有時為 `None`
    pub fn artifact(&self, id: &str) -> Result<Option<Artifact>> {
        Ok(self.artifacts(None, Some(id))?.pop())
    }

    /// 一段對話的、一份，或全部；最近更新的在前
    pub fn artifacts(&self, chat: Option<&str>, id: Option<&str>) -> Result<Vec<Artifact>> {
        let mut q = self
            .conn
            .prepare(
                "SELECT a.id, a.title, a.name, a.chat, c.title, c.agent, c.parent, a.updated_ms, a.options,
                        a.recommended, a.waiting AND c.state != 'closed', a.answer, v.version, v.bytes, v.created_ms
                 FROM artifacts a JOIN artifact_versions v ON v.artifact = a.id JOIN chats c ON c.id = a.chat
                 WHERE (?1 IS NULL OR a.chat = ?1) AND (?2 IS NULL OR a.id = ?2)
                   AND (?1 IS NOT NULL OR ?2 IS NOT NULL
                        OR v.version = (SELECT MAX(version) FROM artifact_versions WHERE artifact = a.id))
                 ORDER BY a.updated_ms DESC, a.id, v.version DESC",
            )
            .map_err(|e| self.db(e))?;
        let rows = q
            .query_map(params![chat, id], |r| {
                let list: String = r.get(8)?;
                Ok(Artifact {
                    id: r.get(0)?,
                    title: r.get(1)?,
                    name: r.get(2)?,
                    chat: r.get(3)?,
                    chat_title: r.get(4)?,
                    agent: r.get(5)?,
                    main: r.get(6)?,
                    updated_ms: r.get(7)?,
                    options: Options {
                        list: serde_json::from_str(&list).unwrap_or_default(),
                        recommended: r.get(9)?,
                    },
                    waiting: r.get(10)?,
                    answer: r.get(11)?,
                    versions: vec![Version {
                        version: int(r.get(12)?),
                        bytes: int(r.get(13)?),
                        created_ms: r.get(14)?,
                    }],
                })
            })
            .map_err(|e| self.db(e))?;
        let mut out: Vec<Artifact> = Vec::new();
        for r in rows {
            let mut a = r.map_err(|e| self.db(e))?;
            match out.last_mut() {
                Some(last) if last.id == a.id => last.versions.append(&mut a.versions),
                _ => out.push(a),
            }
        }
        Ok(out)
    }

    /// 使用者在 `chat` 說話了：這段對話等他選的都不再等。`picked` 是他看著哪一份送出的與選了什麼 (可以是別段對話的)
    pub fn artifacts_answered(&self, chat: &str, picked: Option<(&str, Option<&str>)>) -> Result<()> {
        if let Some((id, choice)) = picked {
            self.conn
                .execute(
                    "UPDATE artifacts SET waiting = 0, answer = COALESCE(?2, answer) WHERE id = ?1",
                    params![id, choice],
                )
                .map_err(|e| self.db(e))?;
        }
        self.conn
            .execute("UPDATE artifacts SET waiting = 0 WHERE chat = ?1 AND waiting", [chat])
            .map(drop)
            .map_err(|e| self.db(e))
    }

    /// 刪除對話已不在的；回傳留下的 (id、版本)
    pub fn artifacts_prune(&self) -> Result<Vec<(String, u64)>> {
        self.immediate(|| {
            for sql in [
                "DELETE FROM artifacts WHERE chat NOT IN (SELECT id FROM chats)",
                "DELETE FROM artifact_versions WHERE artifact NOT IN (SELECT id FROM artifacts)",
            ] {
                self.conn.execute(sql, []).map_err(|e| self.db(e))?;
            }
            let all = self.artifact_versions_where("1 = 1", [])?;
            Ok(all.into_iter().map(|(id, v, _)| (id, v)).collect())
        })
    }

    /// (id、版本、大小)；`v` 是版本，`a` 是它的 Artifact
    fn artifact_versions_where(&self, cond: &str, p: impl rusqlite::Params) -> Result<Vec<(String, u64, u64)>> {
        let mut q = self
            .conn
            .prepare(&format!(
                "SELECT v.artifact, v.version, v.bytes FROM artifact_versions v JOIN artifacts a ON a.id = v.artifact
                 WHERE {cond}"
            ))
            .map_err(|e| self.db(e))?;
        q.query_map(p, |r| Ok((r.get(0)?, int(r.get(1)?), int(r.get(2)?))))
            .map_err(|e| self.db(e))?
            .collect::<rusqlite::Result<_>>()
            .map_err(|e| self.db(e))
    }
}
