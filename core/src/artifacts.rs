//! Agent 交給使用者看的 Artifact (`docs/web/artifacts.md`)：`artifacts`、`artifact_versions` 表，是 [`Store`] 的子模組。

use rusqlite::{OptionalExtension, params};

use super::Store;
use crate::error::{Error, Result};
use crate::time;

/// 每份保留的版本、每段對話的份數、全部的上限 (bytes)
pub const MAX_VERSIONS: i64 = 20;
pub const MAX_PER_CHAT: i64 = 50;
pub const MAX_TOTAL: u64 = 1024 * 1024 * 1024;

/// 交出的一版
pub struct New<'a> {
    pub chat: &'a str,
    pub path: &'a str,
    pub name: &'a str,
    /// 沒有時沿用上一版的；第一版用檔名
    pub title: Option<&'a str>,
    pub bytes: u64,
    pub sha256: &'a str,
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
                .unwrap_or_else(|| a.name.to_string());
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
                        "this chat already has {MAX_PER_CHAT} artifacts; write to a file you showed before to add a version to it"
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
                    "the artifact area is full ({} MiB); artifacts are deleted with their chat, so the user can archive chats they no longer need",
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

    /// 這段對話的全部，最近更新的在前
    pub fn artifacts(&self, chat: &str) -> Result<Vec<Artifact>> {
        let mut q = self
            .conn
            .prepare(
                "SELECT a.id, a.title, a.name, v.version, v.bytes, v.created_ms
                 FROM artifacts a JOIN artifact_versions v ON v.artifact = a.id
                 WHERE a.chat = ?1 ORDER BY a.updated_ms DESC, a.id, v.version DESC",
            )
            .map_err(|e| self.db(e))?;
        let rows = q
            .query_map([chat], |r| {
                Ok((
                    [r.get::<_, String>(0)?, r.get(1)?, r.get(2)?],
                    Version {
                        version: int(r.get(3)?),
                        bytes: int(r.get(4)?),
                        created_ms: r.get(5)?,
                    },
                ))
            })
            .map_err(|e| self.db(e))?;
        let mut out: Vec<Artifact> = Vec::new();
        for r in rows {
            let ([id, title, name], v) = r.map_err(|e| self.db(e))?;
            match out.last_mut() {
                Some(a) if a.id == id => a.versions.push(v),
                _ => out.push(Artifact {
                    id,
                    title,
                    name,
                    versions: vec![v],
                }),
            }
        }
        Ok(out)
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
