//! Core SQLite helpers backing ARW's memory overlay: schema migrations,
//! hybrid retrieval primitives, and lightweight ranking utilities.

use anyhow::Result;
use chrono::{DateTime, Duration, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Utc};
use rusqlite::{params, params_from_iter, Connection};
use serde::Serialize;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::cmp::Ordering;
use std::collections::HashMap;
use uuid::Uuid;

const SELECT_COLUMN_LIST: &[&str] = &[
    "id",
    "lane",
    "kind",
    "key",
    "value",
    "tags",
    "hash",
    "embed",
    "embed_blob",
    "embed_hint",
    "score",
    "prob",
    "created",
    "updated",
    "agent_id",
    "project_id",
    "persona_id",
    "text",
    "durability",
    "trust",
    "privacy",
    "ttl_s",
    "keywords",
    "entities",
    "source",
    "links",
    "extra",
];

/// Summary of a memory record removed by the hygiene pass.
#[derive(Debug, Clone, Serialize)]
pub struct MemoryGcCandidate {
    pub id: String,
    pub lane: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub durability: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ttl_s: Option<i64>,
    pub created: String,
    pub updated: String,
    pub reason: MemoryGcReason,
}

/// Reason why a memory record was reclaimed.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MemoryGcReason {
    TtlExpired { ttl_s: i64, expired_at: String },
    LaneCap { cap: usize, overflow: usize },
}

fn select_columns(prefix: Option<&str>) -> String {
    match prefix {
        Some(p) => SELECT_COLUMN_LIST
            .iter()
            .map(|col| format!("{p}.{col}"))
            .collect::<Vec<_>>()
            .join(","),
        None => SELECT_COLUMN_LIST.join(","),
    }
}

/// Lightweight wrapper around a `rusqlite::Connection` that exposes
/// memory-specific helpers (schema setup + CRUD/search primitives).
pub struct MemoryStore<'c> {
    conn: &'c Connection,
}

pub struct MemoryInsertArgs<'a> {
    pub id: Option<&'a str>,
    pub lane: &'a str,
    pub kind: Option<&'a str>,
    pub key: Option<&'a str>,
    pub value: &'a Value,
    pub embed: Option<&'a [f32]>,
    pub embed_hint: Option<&'a str>,
    pub tags: Option<&'a [String]>,
    pub score: Option<f64>,
    pub prob: Option<f64>,
    pub agent_id: Option<&'a str>,
    pub project_id: Option<&'a str>,
    pub persona_id: Option<&'a str>,
    pub text: Option<&'a str>,
    pub durability: Option<&'a str>,
    pub trust: Option<f64>,
    pub privacy: Option<&'a str>,
    pub ttl_s: Option<i64>,
    pub keywords: Option<&'a [String]>,
    pub entities: Option<&'a Value>,
    pub source: Option<&'a Value>,
    pub links: Option<&'a Value>,
    pub extra: Option<&'a Value>,
    pub hash: Option<String>,
}

impl<'a> MemoryInsertArgs<'a> {
    pub fn compute_hash(&self) -> String {
        let mut hasher = Sha256::new();
        hasher.update(self.lane.as_bytes());
        if let Some(kind) = self.kind {
            hasher.update(kind.as_bytes());
        }
        if let Some(key) = self.key {
            hasher.update(key.as_bytes());
        }
        if let Some(agent) = self.agent_id {
            hasher.update(agent.as_bytes());
        }
        if let Some(project) = self.project_id {
            hasher.update(project.as_bytes());
        }
        if let Some(persona) = self.persona_id {
            hasher.update(persona.as_bytes());
        }
        if let Some(text) = self.text {
            hasher.update(text.as_bytes());
        }
        if let Ok(bytes) = serde_json::to_vec(self.value) {
            hasher.update(bytes);
        }
        format!("{:x}", hasher.finalize())
    }
}

#[derive(Clone, Debug)]
pub struct MemoryInsertOwned {
    pub id: Option<String>,
    pub lane: String,
    pub kind: Option<String>,
    pub key: Option<String>,
    pub value: Value,
    pub embed: Option<Vec<f32>>,
    pub embed_hint: Option<String>,
    pub tags: Option<Vec<String>>,
    pub score: Option<f64>,
    pub prob: Option<f64>,
    pub agent_id: Option<String>,
    pub project_id: Option<String>,
    pub persona_id: Option<String>,
    pub text: Option<String>,
    pub durability: Option<String>,
    pub trust: Option<f64>,
    pub privacy: Option<String>,
    pub ttl_s: Option<i64>,
    pub keywords: Option<Vec<String>>,
    pub entities: Option<Value>,
    pub source: Option<Value>,
    pub links: Option<Value>,
    pub extra: Option<Value>,
    pub hash: Option<String>,
}

impl MemoryInsertOwned {
    pub fn to_args(&self) -> MemoryInsertArgs<'_> {
        MemoryInsertArgs {
            id: self.id.as_deref(),
            lane: &self.lane,
            kind: self.kind.as_deref(),
            key: self.key.as_deref(),
            value: &self.value,
            embed: self.embed.as_deref(),
            embed_hint: self.embed_hint.as_deref(),
            tags: self.tags.as_deref(),
            score: self.score,
            prob: self.prob,
            agent_id: self.agent_id.as_deref(),
            project_id: self.project_id.as_deref(),
            persona_id: self.persona_id.as_deref(),
            text: self.text.as_deref(),
            durability: self.durability.as_deref(),
            trust: self.trust,
            privacy: self.privacy.as_deref(),
            ttl_s: self.ttl_s,
            keywords: self.keywords.as_deref(),
            entities: self.entities.as_ref(),
            source: self.source.as_ref(),
            links: self.links.as_ref(),
            extra: self.extra.as_ref(),
            hash: self.hash.clone(),
        }
    }

    pub fn compute_hash(&self) -> String {
        self.to_args().compute_hash()
    }
}

#[derive(Clone)]
struct RankedCandidate {
    id: String,
    cscore: f32,
    sim: f32,
    fts_hit: bool,
}

struct CandidateRow {
    id: String,
    updated: Option<String>,
    score: Option<f64>,
    embed_text: Option<String>,
    embed_blob: Option<Vec<u8>>,
}

fn build_ranked_candidate(
    row: CandidateRow,
    embed: Option<&[f32]>,
    now: &DateTime<Utc>,
    lexical_rank: Option<usize>,
) -> RankedCandidate {
    let embed_vec = match row.embed_blob {
        Some(blob) => decode_embed_blob(&blob),
        None => row
            .embed_text
            .as_ref()
            .and_then(|s| parse_embedding(s.as_str()).ok()),
    };
    let mut sim = 0f32;
    if let (Some(candidate_embed), Some(target_embed)) = (embed_vec.as_ref(), embed) {
        if candidate_embed.len() == target_embed.len() && !target_embed.is_empty() {
            sim = cosine_sim(target_embed, candidate_embed);
        }
    }
    let recency = row
        .updated
        .as_deref()
        .and_then(parse_timestamp)
        .map(|t| {
            let age = now.signed_duration_since(t).num_seconds().max(0) as f64;
            let hl = 6.0f64 * 3600.0f64;
            ((-age / hl).exp()) as f32
        })
        .unwrap_or(0.5);
    let util = row.score.map(|s| s.clamp(0.0, 1.0) as f32).unwrap_or(0.0);
    let w_sim = 0.5f32;
    let w_fts = 0.2f32;
    let w_rec = 0.2f32;
    let w_util = 0.1f32;
    let fts_score = lexical_rank.map_or(0.0, |rank| 1.0 / (1.0 + rank as f32));
    let cscore = w_sim * sim + w_fts * fts_score + w_rec * recency + w_util * util;
    RankedCandidate {
        id: row.id,
        cscore,
        sim,
        fts_hit: lexical_rank.is_some(),
    }
}

// Keep explicit FTS expressions working. Retry ordinary prose only when SQLite
// rejects the MATCH expression itself; storage errors must reach the caller.
fn search_fts<T>(query: &str, mut search: impl FnMut(&str) -> Result<T>) -> Result<T> {
    match search(query) {
        Err(err)
            if matches!(err.downcast_ref::<rusqlite::Error>(),
            Some(rusqlite::Error::SqliteFailure(_, Some(msg))) if
                msg.starts_with("fts5: syntax error") || msg == "unterminated string"
                || msg.starts_with("no such column:") || msg.starts_with("unknown special query:")) =>
        {
            let mut seen = std::collections::HashSet::new();
            let terms: Vec<_> = query
                .split(|c: char| !c.is_alphanumeric())
                .filter(|part| !part.is_empty())
                .map(str::to_lowercase)
                .filter(|part| seen.insert(part.clone()))
                .map(|part| format!("\"{part}\""))
                .collect();
            if terms.is_empty() {
                search("\"\"")
            } else {
                search(&terms.join(" OR "))
            }
        }
        result => result,
    }
}

impl<'c> MemoryStore<'c> {
    pub fn new(conn: &'c Connection) -> Self {
        Self { conn }
    }

    pub fn migrate(conn: &Connection) -> Result<()> {
        conn.execute_batch(
            r#"
            CREATE TABLE IF NOT EXISTS memory_records (
              id TEXT PRIMARY KEY,
              lane TEXT NOT NULL,
              kind TEXT,
              key TEXT,
              value TEXT NOT NULL,
              tags TEXT,
              hash TEXT,
              embed TEXT,
              embed_blob BLOB,
              embed_hint TEXT,
              score REAL,
              prob REAL,
              agent_id TEXT,
              project_id TEXT,
              persona_id TEXT,
              text TEXT,
              durability TEXT,
              trust REAL,
              privacy TEXT,
              ttl_s INTEGER,
              keywords TEXT,
              entities TEXT,
              source TEXT,
              links TEXT,
              extra TEXT,
              created TEXT NOT NULL,
              updated TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_mem_lane ON memory_records(lane);
            CREATE INDEX IF NOT EXISTS idx_mem_key ON memory_records(key);
            CREATE INDEX IF NOT EXISTS idx_mem_hash ON memory_records(hash);
            CREATE INDEX IF NOT EXISTS idx_mem_agent_project ON memory_records(agent_id, project_id, updated DESC);
            CREATE INDEX IF NOT EXISTS idx_mem_updated ON memory_records(updated DESC);
            CREATE INDEX IF NOT EXISTS idx_mem_lane_updated ON memory_records(lane, updated DESC);
            CREATE INDEX IF NOT EXISTS idx_mem_persona_updated ON memory_records(persona_id, updated DESC);

            CREATE TABLE IF NOT EXISTS memory_links (
              src_id TEXT NOT NULL,
              dst_id TEXT NOT NULL,
              rel TEXT NOT NULL,
              weight REAL,
              created TEXT NOT NULL,
              updated TEXT NOT NULL,
              PRIMARY KEY (src_id,dst_id,rel)
            );
            CREATE INDEX IF NOT EXISTS idx_mem_links_src ON memory_links(src_id);
            "#,
        )?;
        for ddl in [
            "ALTER TABLE memory_records ADD COLUMN embed_blob BLOB",
            "ALTER TABLE memory_records ADD COLUMN embed_hint TEXT",
            "ALTER TABLE memory_records ADD COLUMN agent_id TEXT",
            "ALTER TABLE memory_records ADD COLUMN project_id TEXT",
            "ALTER TABLE memory_records ADD COLUMN persona_id TEXT",
            "ALTER TABLE memory_records ADD COLUMN text TEXT",
            "ALTER TABLE memory_records ADD COLUMN durability TEXT",
            "ALTER TABLE memory_records ADD COLUMN trust REAL",
            "ALTER TABLE memory_records ADD COLUMN privacy TEXT",
            "ALTER TABLE memory_records ADD COLUMN ttl_s INTEGER",
            "ALTER TABLE memory_records ADD COLUMN keywords TEXT",
            "ALTER TABLE memory_records ADD COLUMN entities TEXT",
            "ALTER TABLE memory_records ADD COLUMN source TEXT",
            "ALTER TABLE memory_records ADD COLUMN links TEXT",
            "ALTER TABLE memory_records ADD COLUMN extra TEXT",
            "CREATE INDEX IF NOT EXISTS idx_mem_updated ON memory_records(updated DESC)",
            "CREATE INDEX IF NOT EXISTS idx_mem_lane_updated ON memory_records(lane, updated DESC)",
            "CREATE INDEX IF NOT EXISTS idx_mem_persona_updated ON memory_records(persona_id, updated DESC)",
        ] {
            let _ = conn.execute(ddl, []);
        }
        // The FTS table is derived from memory_records. Rebuild it once when
        // upgrading an older index which omitted the record's source text.
        let tx =
            rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)?;
        let indexed_text: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('memory_fts') WHERE name='text')",
            [],
            |row| row.get(0),
        )?;
        if !indexed_text {
            tx.execute_batch(
                "DROP TABLE IF EXISTS memory_fts;
                 CREATE VIRTUAL TABLE memory_fts USING fts5(id UNINDEXED,lane UNINDEXED,key,value,tags,text);
                 INSERT INTO memory_fts(id,lane,key,value,tags,text)
                 SELECT id,lane,key,value,tags,text FROM memory_records;",
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn insert_memory(&self, args: &MemoryInsertArgs<'_>) -> Result<String> {
        let (id, _) = self.insert_memory_with_record(args)?;
        Ok(id)
    }

    pub fn insert_memory_with_record(
        &self,
        args: &MemoryInsertArgs<'_>,
    ) -> Result<(String, Value)> {
        let now = Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let value_s = serde_json::to_string(args.value).unwrap_or_else(|_| "{}".to_string());
        let (embed_s, embed_blob) = if let Some(values) = args.embed {
            let arr: Vec<String> = values.iter().map(|f| f.to_string()).collect();
            (
                Some(format!("[{}]", arr.join(","))),
                Some(encode_embed_blob(values)),
            )
        } else {
            (None, None)
        };
        let hash = args.hash.clone().unwrap_or_else(|| args.compute_hash());
        let id = args
            .id
            .map(|s| s.to_string())
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        let tags_joined = args.tags.map(|ts| ts.join(","));
        let keywords_joined = args.keywords.map(|kw| kw.join(","));
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "INSERT OR REPLACE INTO memory_records(
                id,lane,kind,key,value,tags,hash,embed,embed_blob,embed_hint,score,prob,
                agent_id,project_id,persona_id,text,durability,trust,privacy,ttl_s,keywords,entities,source,links,extra,created,updated
            ) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
            params![
                id,
                args.lane,
                args.kind,
                args.key,
                value_s.clone(),
                tags_joined.clone(),
                hash.clone(),
                embed_s,
                embed_blob,
                args.embed_hint,
                args.score,
                args.prob,
                args.agent_id,
                args.project_id,
                args.persona_id,
                args.text,
                args.durability,
                args.trust,
                args.privacy,
                args.ttl_s,
                keywords_joined.clone(),
                args.entities.and_then(|v| serde_json::to_string(v).ok()),
                args.source.and_then(|v| serde_json::to_string(v).ok()),
                args.links.and_then(|v| serde_json::to_string(v).ok()),
                args.extra.and_then(|v| serde_json::to_string(v).ok()),
                now.clone(),
                now.clone(),
            ],
        )?;
        tx.execute("DELETE FROM memory_fts WHERE id=?", params![id.as_str()])?;
        tx.execute(
            "INSERT INTO memory_fts(id,lane,key,value,tags,text) VALUES(?,?,?,?,?,?)",
            params![
                &id,
                args.lane,
                args.key,
                &value_s,
                tags_joined.as_deref(),
                args.text
            ],
        )?;
        tx.commit()?;

        let mut map = Map::new();
        map.insert("id".into(), json!(id.clone()));
        map.insert("lane".into(), json!(args.lane));
        if let Some(kind) = args.kind {
            map.insert("kind".into(), json!(kind));
        }
        if let Some(key) = args.key {
            map.insert("key".into(), json!(key));
        }
        map.insert("value".into(), args.value.clone());

        let tags_array = tags_joined
            .as_ref()
            .map(|s| split_list(s))
            .unwrap_or_default();
        map.insert("tags".into(), Value::Array(tags_array));
        map.insert("hash".into(), json!(hash));

        if let Some(embed) = args.embed {
            if !embed.is_empty() {
                map.insert("embed".into(), json!(embed.to_vec()));
            }
        }
        if let Some(hint) = args.embed_hint {
            map.insert("embed_hint".into(), json!(hint));
        }
        if let Some(score) = args.score {
            map.insert("score".into(), json!(score));
        }
        if let Some(prob) = args.prob {
            map.insert("prob".into(), json!(prob));
        }
        map.insert("created".into(), json!(now.clone()));
        map.insert("updated".into(), json!(now));
        if let Some(agent) = args.agent_id {
            map.insert("agent_id".into(), json!(agent));
        }
        if let Some(project) = args.project_id {
            map.insert("project_id".into(), json!(project));
        }
        if let Some(persona) = args.persona_id {
            map.insert("persona_id".into(), json!(persona));
        }
        if let Some(text) = args.text {
            map.insert("text".into(), json!(text));
        }
        if let Some(durability) = args.durability {
            map.insert("durability".into(), json!(durability));
        }
        if let Some(trust) = args.trust {
            map.insert("trust".into(), json!(trust));
        }
        if let Some(privacy) = args.privacy {
            map.insert("privacy".into(), json!(privacy));
        }
        if let Some(ttl) = args.ttl_s {
            map.insert("ttl_s".into(), json!(ttl));
        }
        if let Some(keywords) = keywords_joined {
            let kw = split_list(&keywords);
            if !kw.is_empty() {
                map.insert("keywords".into(), Value::Array(kw));
            }
        }
        if let Some(entities) = args.entities.cloned() {
            map.insert("entities".into(), entities);
        }
        if let Some(source) = args.source.cloned() {
            map.insert("source".into(), source);
        }
        if let Some(links) = args.links.cloned() {
            map.insert("links".into(), links);
        }
        if let Some(extra) = args.extra.cloned() {
            map.insert("extra".into(), extra);
        }

        Ok((id, Value::Object(map)))
    }

    pub fn search_memory(&self, query: &str, lane: Option<&str>, limit: i64) -> Result<Vec<Value>> {
        let mut out = Vec::new();
        let like_q = format!("%{}%", query);
        if let Some(l) = lane {
            let sql = format!(
                "SELECT {cols} FROM memory_records
                 WHERE lane=? AND (COALESCE(key,'') LIKE ? OR COALESCE(value,'') LIKE ? OR COALESCE(tags,'') LIKE ?)
                 ORDER BY updated DESC LIMIT ?",
                cols = select_columns(None)
            );
            let mut stmt = self.conn.prepare(&sql)?;
            let mut rows = stmt.query(params![l, like_q, like_q, like_q, limit])?;
            while let Some(r) = rows.next()? {
                out.push(row_to_value(r)?);
            }
        } else {
            let sql = format!(
                "SELECT {cols} FROM memory_records
                 WHERE (COALESCE(key,'') LIKE ? OR COALESCE(value,'') LIKE ? OR COALESCE(tags,'') LIKE ?)
                 ORDER BY updated DESC LIMIT ?",
                cols = select_columns(None)
            );
            let mut stmt = self.conn.prepare(&sql)?;
            let mut rows = stmt.query(params![like_q, like_q, like_q, limit])?;
            while let Some(r) = rows.next()? {
                out.push(row_to_value(r)?);
            }
        }
        Ok(out)
    }

    pub fn fts_search_memory(
        &self,
        query: &str,
        lane: Option<&str>,
        limit: i64,
    ) -> Result<Vec<Value>> {
        search_fts(query, |q| self.fts_search_expression(q, lane, limit))
    }

    fn fts_search_expression(
        &self,
        query: &str,
        lane: Option<&str>,
        limit: i64,
    ) -> Result<Vec<Value>> {
        let mut out = Vec::new();
        if let Some(l) = lane {
            let sql = format!(
                "SELECT {cols}
                 FROM memory_records r JOIN memory_fts f ON f.id=r.id
                 WHERE f.memory_fts MATCH ? AND f.lane=?
                 ORDER BY f.rank, r.updated DESC, r.id LIMIT ?",
                cols = select_columns(Some("r"))
            );
            let mut stmt = self.conn.prepare(&sql)?;
            let mut rows = stmt.query(params![query, l, limit])?;
            while let Some(r) = rows.next()? {
                out.push(row_to_value(r)?);
            }
        } else {
            let sql = format!(
                "SELECT {cols}
                 FROM memory_records r JOIN memory_fts f ON f.id=r.id
                 WHERE f.memory_fts MATCH ?
                 ORDER BY f.rank, r.updated DESC, r.id LIMIT ?",
                cols = select_columns(Some("r"))
            );
            let mut stmt = self.conn.prepare(&sql)?;
            let mut rows = stmt.query(params![query, limit])?;
            while let Some(r) = rows.next()? {
                out.push(row_to_value(r)?);
            }
        }
        Ok(out)
    }

    fn hydrate_ranked(&self, ranked: Vec<RankedCandidate>) -> Result<Vec<Value>> {
        if ranked.is_empty() {
            return Ok(Vec::new());
        }
        let ids: Vec<String> = ranked.iter().map(|c| c.id.clone()).collect();
        let mut records = self.get_memory_many(&ids)?;
        let mut ordered = Vec::with_capacity(ranked.len());
        for candidate in ranked {
            if let Some(mut value) = records.remove(&candidate.id) {
                if let Some(obj) = value.as_object_mut() {
                    obj.insert("cscore".into(), json!(candidate.cscore));
                    obj.insert("sim".into(), json!(candidate.sim));
                    obj.insert("_fts_hit".into(), Value::Bool(candidate.fts_hit));
                }
                ordered.push(value);
            }
        }
        Ok(ordered)
    }

    pub fn search_memory_by_embedding(
        &self,
        embed: &[f32],
        lane: Option<&str>,
        limit: i64,
    ) -> Result<Vec<Value>> {
        if embed.is_empty() || limit <= 0 {
            return Ok(Vec::new());
        }
        let limit_usize = limit as usize;
        let sql = if lane.is_some() {
            "SELECT id,updated,score,embed,embed_blob \
             FROM memory_records \
             WHERE lane=? ORDER BY updated DESC LIMIT 1000"
        } else {
            "SELECT id,updated,score,embed,embed_blob \
             FROM memory_records ORDER BY updated DESC LIMIT 1000"
        };
        let mut stmt = self.conn.prepare(sql)?;
        let mut rows = if let Some(l) = lane {
            stmt.query(params![l])?
        } else {
            stmt.query([])?
        };
        let mut ranked: Vec<RankedCandidate> = Vec::new();
        let now = Utc::now();
        while let Some(row) = rows.next()? {
            let id: String = row.get(0)?;
            let updated: Option<String> = row.get(1)?;
            let score: Option<f64> = row.get(2)?;
            let embed_text: Option<String> = row.get(3)?;
            let embed_blob: Option<Vec<u8>> = row.get(4)?;
            ranked.push(build_ranked_candidate(
                CandidateRow {
                    id,
                    updated,
                    score,
                    embed_text,
                    embed_blob,
                },
                Some(embed),
                &now,
                None,
            ));
        }
        if ranked.len() > limit_usize {
            ranked.select_nth_unstable_by(limit_usize.saturating_sub(1), |a, b| {
                b.cscore.partial_cmp(&a.cscore).unwrap_or(Ordering::Equal)
            });
            ranked.truncate(limit_usize);
        }
        ranked.sort_by(|a, b| b.cscore.partial_cmp(&a.cscore).unwrap_or(Ordering::Equal));
        self.hydrate_ranked(ranked)
    }

    pub fn select_memory_hybrid(
        &self,
        query: Option<&str>,
        embed: Option<&[f32]>,
        lane: Option<&str>,
        limit: i64,
    ) -> Result<Vec<Value>> {
        match query {
            Some(q) => search_fts(q, |expr| {
                self.select_hybrid_expression(Some(expr), embed, lane, limit)
            }),
            None => self.select_hybrid_expression(None, embed, lane, limit),
        }
    }

    fn select_hybrid_expression(
        &self,
        query: Option<&str>,
        embed: Option<&[f32]>,
        lane: Option<&str>,
        limit: i64,
    ) -> Result<Vec<Value>> {
        if limit <= 0 {
            return Ok(Vec::new());
        }
        let limit_usize = limit as usize;
        let fetch_cap = limit.max(1);
        let mut ranked: Vec<RankedCandidate> = Vec::new();
        let now = Utc::now();

        if let Some(qs) = query {
            if !qs.is_empty() {
                let sql = if lane.is_some() {
                    "SELECT r.id,r.updated,r.score,r.embed,r.embed_blob \
                     FROM memory_records r JOIN memory_fts f ON f.id=r.id \
                     WHERE f.memory_fts MATCH ? AND f.lane=? \
                     ORDER BY f.rank, r.updated DESC, r.id LIMIT ?"
                } else {
                    "SELECT r.id,r.updated,r.score,r.embed,r.embed_blob \
                     FROM memory_records r JOIN memory_fts f ON f.id=r.id \
                     WHERE f.memory_fts MATCH ? \
                     ORDER BY f.rank, r.updated DESC, r.id LIMIT ?"
                };
                let mut stmt = self.conn.prepare(sql)?;
                let mut rows = if let Some(lane_name) = lane {
                    stmt.query(params![qs, lane_name, fetch_cap])?
                } else {
                    stmt.query(params![qs, fetch_cap])?
                };
                while let Some(row) = rows.next()? {
                    let id: String = row.get(0)?;
                    let updated: Option<String> = row.get(1)?;
                    let score: Option<f64> = row.get(2)?;
                    let embed_text: Option<String> = row.get(3)?;
                    let embed_blob: Option<Vec<u8>> = row.get(4)?;
                    ranked.push(build_ranked_candidate(
                        CandidateRow {
                            id,
                            updated,
                            score,
                            embed_text,
                            embed_blob,
                        },
                        embed,
                        &now,
                        Some(ranked.len()),
                    ));
                }
            }
        }

        if ranked.is_empty() {
            let sql = if lane.is_some() {
                "SELECT id,updated,score,embed,embed_blob \
                 FROM memory_records WHERE lane=? \
                 ORDER BY updated DESC LIMIT ?"
            } else {
                "SELECT id,updated,score,embed,embed_blob \
                 FROM memory_records ORDER BY updated DESC LIMIT ?"
            };
            let mut stmt = self.conn.prepare(sql)?;
            let mut rows = if let Some(lane_name) = lane {
                stmt.query(params![lane_name, fetch_cap])?
            } else {
                stmt.query(params![fetch_cap])?
            };
            while let Some(row) = rows.next()? {
                let id: String = row.get(0)?;
                let updated: Option<String> = row.get(1)?;
                let score: Option<f64> = row.get(2)?;
                let embed_text: Option<String> = row.get(3)?;
                let embed_blob: Option<Vec<u8>> = row.get(4)?;
                ranked.push(build_ranked_candidate(
                    CandidateRow {
                        id,
                        updated,
                        score,
                        embed_text,
                        embed_blob,
                    },
                    embed,
                    &now,
                    None,
                ));
            }
        }

        if ranked.len() > limit_usize {
            ranked.select_nth_unstable_by(limit_usize.saturating_sub(1), |a, b| {
                b.cscore.partial_cmp(&a.cscore).unwrap_or(Ordering::Equal)
            });
            ranked.truncate(limit_usize);
        }
        ranked.sort_by(|a, b| b.cscore.partial_cmp(&a.cscore).unwrap_or(Ordering::Equal));
        self.hydrate_ranked(ranked)
    }

    pub fn expired_candidates(
        &self,
        now: DateTime<Utc>,
        limit: usize,
    ) -> Result<Vec<MemoryGcCandidate>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let mut stmt = self.conn.prepare(
            "SELECT id,lane,kind,project_id,agent_id,durability,ttl_s,created,updated \
             FROM memory_records \
             WHERE ttl_s IS NOT NULL AND ttl_s > 0 \
               AND (strftime('%s', created) + ttl_s) <= ?1 \
             ORDER BY updated ASC, id ASC \
             LIMIT ?2",
        )?;
        let mut rows = stmt.query(params![now.timestamp(), limit as i64])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            let ttl = row.get::<_, Option<i64>>(6)?.unwrap_or(0);
            let created: String = row.get(7)?;
            let expired_at = parse_timestamp(&created)
                .unwrap_or(now)
                .checked_add_signed(Duration::seconds(ttl))
                .unwrap_or(now)
                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
            out.push(build_gc_candidate(
                row,
                MemoryGcReason::TtlExpired {
                    ttl_s: ttl,
                    expired_at,
                },
            )?);
        }
        Ok(out)
    }

    pub fn lane_overflow_candidates(
        &self,
        lane: &str,
        cap: usize,
        limit: usize,
    ) -> Result<Vec<MemoryGcCandidate>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let total: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM memory_records WHERE lane = ?1",
                params![lane],
                |row| row.get(0),
            )
            .unwrap_or(0);
        if total <= cap as i64 {
            return Ok(Vec::new());
        }
        let overflow = (total as usize).saturating_sub(cap);
        let fetch = overflow.min(limit);
        if fetch == 0 {
            return Ok(Vec::new());
        }
        let mut stmt = self.conn.prepare(
            "SELECT id,lane,kind,project_id,agent_id,durability,ttl_s,created,updated \
             FROM memory_records \
             WHERE lane = ?1 \
             ORDER BY updated ASC, id ASC \
             LIMIT ?2",
        )?;
        let mut rows = stmt.query(params![lane, fetch as i64])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            out.push(build_gc_candidate(
                row,
                MemoryGcReason::LaneCap { cap, overflow },
            )?);
        }
        Ok(out)
    }

    pub fn delete_records(&self, ids: &[String]) -> Result<usize> {
        if ids.is_empty() {
            return Ok(0);
        }
        let tx = self.conn.unchecked_transaction()?;
        let mut total_deleted = 0usize;

        {
            let mut stmt = tx.prepare("DELETE FROM memory_records WHERE id = ?1")?;
            for id in ids {
                total_deleted = total_deleted.saturating_add(stmt.execute(params![id])?);
            }
        }

        {
            let mut stmt = tx.prepare("DELETE FROM memory_fts WHERE id = ?1")?;
            for id in ids {
                let _ = stmt.execute(params![id])?;
            }
        }

        {
            let mut stmt =
                tx.prepare("DELETE FROM memory_links WHERE src_id = ?1 OR dst_id = ?1")?;
            for id in ids {
                let _ = stmt.execute(params![id])?;
            }
        }

        tx.commit()?;
        Ok(total_deleted)
    }

    pub fn backfill_embed_blobs(&self, batch_limit: usize) -> Result<usize> {
        let limit = batch_limit.clamp(1, 1024);
        let mut to_update: Vec<(String, Vec<u8>)> = Vec::new();
        {
            let mut stmt = self.conn.prepare(
                "SELECT id, embed \
                 FROM memory_records \
                 WHERE embed_blob IS NULL AND embed IS NOT NULL \
                 ORDER BY updated ASC, id ASC \
                 LIMIT ?1",
            )?;
            let mut rows = stmt.query(params![limit as i64])?;
            while let Some(row) = rows.next()? {
                let id: String = row.get(0)?;
                let embed_s: String = row.get(1)?;
                match parse_embedding(embed_s.as_str()) {
                    Ok(vec) if !vec.is_empty() => {
                        to_update.push((id, encode_embed_blob(&vec)));
                    }
                    Ok(_) | Err(_) => {}
                }
            }
        }
        if to_update.is_empty() {
            return Ok(0);
        }
        let count = to_update.len();
        let tx = self.conn.unchecked_transaction()?;
        {
            let mut stmt = tx.prepare("UPDATE memory_records SET embed_blob = ?1 WHERE id = ?2")?;
            for (id, blob) in to_update.into_iter() {
                let _ = stmt.execute(params![blob, id])?;
            }
        }
        tx.commit()?;
        Ok(count)
    }

    pub fn pending_embed_backfill(&self) -> Result<u64> {
        let mut stmt = self.conn.prepare(
            "SELECT COUNT(*) FROM memory_records WHERE embed_blob IS NULL AND embed IS NOT NULL",
        )?;
        let mut rows = stmt.query([])?;
        if let Some(row) = rows.next()? {
            let count: i64 = row.get(0)?;
            Ok(count.max(0) as u64)
        } else {
            Ok(0)
        }
    }

    pub fn insert_memory_link(
        &self,
        src_id: &str,
        dst_id: &str,
        rel: Option<&str>,
        weight: Option<f64>,
    ) -> Result<()> {
        let now = Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let rel = rel.unwrap_or("");
        self.conn.execute(
            "INSERT OR REPLACE INTO memory_links(src_id,dst_id,rel,weight,created,updated) VALUES(?,?,?,?,?,?)",
            params![src_id, dst_id, rel, weight, now, now],
        )?;
        Ok(())
    }

    pub fn list_memory_links(&self, src_id: &str, limit: i64) -> Result<Vec<Value>> {
        let mut stmt = self.conn.prepare(
            "SELECT dst_id,rel,weight,updated FROM memory_links WHERE src_id=? ORDER BY updated DESC LIMIT ?",
        )?;
        let mut rows = stmt.query(params![src_id, limit])?;
        let mut out = Vec::new();
        while let Some(r) = rows.next()? {
            out.push(serde_json::json!({
                "dst_id": r.get::<_, String>(0)?,
                "rel": r.get::<_, String>(1)?,
                "weight": r.get::<_, Option<f64>>(2)?,
                "updated": r.get::<_, String>(3)?,
            }));
        }
        Ok(out)
    }

    pub fn list_memory_links_many(
        &self,
        src_ids: &[String],
        limit_per: i64,
    ) -> Result<HashMap<String, Vec<Value>>> {
        if src_ids.is_empty() || limit_per == 0 {
            return Ok(HashMap::new());
        }
        let placeholders = src_ids.iter().map(|_| "?").collect::<Vec<_>>().join(",");
        if limit_per < 0 {
            let sql = format!(
                "SELECT src_id,dst_id,rel,weight,updated \
                 FROM memory_links \
                 WHERE src_id IN ({placeholders}) \
                 ORDER BY src_id ASC, updated DESC"
            );
            let mut stmt = self.conn.prepare(&sql)?;
            let params = params_from_iter(src_ids.iter().map(|s| s.as_str()));
            let mut rows = stmt.query(params)?;
            let mut out: HashMap<String, Vec<Value>> = HashMap::new();
            while let Some(row) = rows.next()? {
                let src_id: String = row.get(0)?;
                out.entry(src_id.clone()).or_default().push(json!({
                    "dst_id": row.get::<_, String>(1)?,
                    "rel": row.get::<_, String>(2)?,
                    "weight": row.get::<_, Option<f64>>(3)?,
                    "updated": row.get::<_, String>(4)?,
                }));
            }
            return Ok(out);
        }

        let sql = format!(
            "SELECT src_id,dst_id,rel,weight,updated \
             FROM ( \
                 SELECT src_id,dst_id,rel,weight,updated, \
                        ROW_NUMBER() OVER (PARTITION BY src_id ORDER BY updated DESC) AS rn \
                 FROM memory_links \
                 WHERE src_id IN ({placeholders}) \
             ) \
             WHERE rn <= ? \
             ORDER BY src_id ASC, updated DESC"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let mut params: Vec<&dyn rusqlite::ToSql> = Vec::with_capacity(src_ids.len() + 1);
        for id in src_ids {
            params.push(id as &dyn rusqlite::ToSql);
        }
        let limit_param = limit_per;
        params.push(&limit_param);
        let mut rows = stmt.query(&params[..])?;
        let mut out: HashMap<String, Vec<Value>> = HashMap::new();
        while let Some(row) = rows.next()? {
            let src_id: String = row.get(0)?;
            out.entry(src_id.clone()).or_default().push(json!({
                "dst_id": row.get::<_, String>(1)?,
                "rel": row.get::<_, String>(2)?,
                "weight": row.get::<_, Option<f64>>(3)?,
                "updated": row.get::<_, String>(4)?,
            }));
        }
        Ok(out)
    }

    pub fn get_memory(&self, id: &str) -> Result<Option<Value>> {
        let sql = format!(
            "SELECT {cols} FROM memory_records WHERE id=? LIMIT 1",
            cols = select_columns(None)
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let mut rows = stmt.query(params![id])?;
        if let Some(r) = rows.next()? {
            Ok(Some(row_to_value_full(r)?))
        } else {
            Ok(None)
        }
    }

    pub fn get_memory_many(&self, ids: &[String]) -> Result<HashMap<String, Value>> {
        if ids.is_empty() {
            return Ok(HashMap::new());
        }
        let placeholders = ids.iter().map(|_| "?").collect::<Vec<_>>().join(",");
        let sql = format!(
            "SELECT {cols} FROM memory_records WHERE id IN ({placeholders})",
            cols = select_columns(None)
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let params = params_from_iter(ids.iter().map(|s| s.as_str()));
        let mut rows = stmt.query(params)?;
        let mut out = HashMap::with_capacity(ids.len());
        while let Some(row) = rows.next()? {
            let record = row_to_value_full(row)?;
            if let Some(id) = record.get("id").and_then(|v| v.as_str()) {
                out.insert(id.to_string(), record);
            }
        }
        Ok(out)
    }

    pub fn list_recent_memory(&self, lane: Option<&str>, limit: i64) -> Result<Vec<Value>> {
        let mut out = Vec::new();
        if let Some(l) = lane {
            let sql = format!(
                "SELECT {cols} FROM memory_records WHERE lane=? ORDER BY updated DESC LIMIT ?",
                cols = select_columns(None)
            );
            let mut stmt = self.conn.prepare(&sql)?;
            let mut rows = stmt.query(params![l, limit])?;
            while let Some(r) = rows.next()? {
                out.push(row_to_value_full(r)?);
            }
        } else {
            let sql = format!(
                "SELECT {cols} FROM memory_records ORDER BY updated DESC LIMIT ?",
                cols = select_columns(None)
            );
            let mut stmt = self.conn.prepare(&sql)?;
            let mut rows = stmt.query(params![limit])?;
            while let Some(r) = rows.next()? {
                out.push(row_to_value_full(r)?);
            }
        }
        Ok(out)
    }

    pub fn find_memory_by_hash(&self, hash: &str) -> Result<Option<Value>> {
        let sql = format!(
            "SELECT {cols} FROM memory_records WHERE hash=? LIMIT 1",
            cols = select_columns(None)
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let mut rows = stmt.query(params![hash])?;
        if let Some(r) = rows.next()? {
            Ok(Some(row_to_value_full(r)?))
        } else {
            Ok(None)
        }
    }
}

fn build_gc_candidate(
    row: &rusqlite::Row<'_>,
    reason: MemoryGcReason,
) -> Result<MemoryGcCandidate> {
    Ok(MemoryGcCandidate {
        id: row.get(0)?,
        lane: row.get(1)?,
        kind: row.get(2)?,
        project_id: row.get(3)?,
        agent_id: row.get(4)?,
        durability: row.get(5)?,
        ttl_s: row.get(6)?,
        created: row.get(7)?,
        updated: row.get(8)?,
        reason,
    })
}

fn parse_timestamp(raw: &str) -> Option<DateTime<Utc>> {
    parse_timestamp_fast(raw).or_else(|| {
        DateTime::parse_from_rfc3339(raw)
            .map(|dt| dt.with_timezone(&Utc))
            .ok()
    })
}

fn parse_timestamp_fast(raw: &str) -> Option<DateTime<Utc>> {
    let bytes = raw.as_bytes();
    if bytes.len() < 20 {
        return None;
    }
    // Fast path only handles canonical RFC3339 with millisecond precision (e.g. 2024-12-31T23:59:59.123Z)
    // produced by to_rfc3339_opts(..., true). Fallback handles edge cases.
    if matches!(
        (
            bytes.get(4),
            bytes.get(7),
            bytes.get(10),
            bytes.get(13),
            bytes.get(16)
        ),
        (Some(b'-'), Some(b'-'), Some(b'T'), Some(b':'), Some(b':'))
    ) {
        let year = raw.get(0..4)?.parse::<i32>().ok()?;
        let month = raw.get(5..7)?.parse::<u32>().ok()?;
        let day = raw.get(8..10)?.parse::<u32>().ok()?;
        let hour = raw.get(11..13)?.parse::<u32>().ok()?;
        let minute = raw.get(14..16)?.parse::<u32>().ok()?;
        let second = raw.get(17..19)?.parse::<u32>().ok()?;

        let mut cursor = 19usize;
        let mut nanos: u32 = 0;
        if matches!(bytes.get(cursor), Some(b'.')) {
            cursor += 1;
            let start = cursor;
            while cursor < bytes.len() && bytes[cursor].is_ascii_digit() {
                cursor += 1;
            }
            let frac = raw.get(start..cursor)?;
            if frac.is_empty() || frac.len() > 9 {
                return None;
            }
            let parsed = frac.parse::<u32>().ok()?;
            let scale = 10u32.checked_pow(9u32.saturating_sub(frac.len() as u32))?;
            nanos = parsed.checked_mul(scale)?;
        }

        match bytes.get(cursor)? {
            b'Z' => {
                cursor += 1;
            }
            _ => return None,
        }

        if cursor != bytes.len() {
            return None;
        }

        let date = NaiveDate::from_ymd_opt(year, month, day)?;
        let time = NaiveTime::from_hms_nano_opt(hour, minute, second, nanos)?;
        let naive = NaiveDateTime::new(date, time);
        return Some(Utc.from_utc_datetime(&naive));
    }

    None
}

fn row_to_value(row: &rusqlite::Row<'_>) -> Result<Value> {
    row_to_value_common(row)
}

fn row_to_value_full(row: &rusqlite::Row<'_>) -> Result<Value> {
    row_to_value_common(row)
}

fn row_to_value_common(row: &rusqlite::Row<'_>) -> Result<Value> {
    let mut map = Map::new();
    map.insert("id".into(), json!(row.get::<_, String>(0)?));
    map.insert("lane".into(), json!(row.get::<_, String>(1)?));
    if let Some(kind) = row.get::<_, Option<String>>(2)? {
        map.insert("kind".into(), json!(kind));
    }
    if let Some(key) = row.get::<_, Option<String>>(3)? {
        map.insert("key".into(), json!(key));
    }

    let value_s: String = row.get(4)?;
    let value_v =
        serde_json::from_str::<Value>(&value_s).unwrap_or_else(|_| Value::Object(Map::new()));
    map.insert("value".into(), value_v);

    let tags_value = row
        .get::<_, Option<String>>(5)?
        .map(|s| split_list(&s))
        .unwrap_or_default();
    map.insert("tags".into(), Value::Array(tags_value));

    if let Some(hash) = row.get::<_, Option<String>>(6)? {
        map.insert("hash".into(), json!(hash));
    }

    let embed_vec = match row.get::<_, Option<Vec<u8>>>(8)? {
        Some(blob) => decode_embed_blob(&blob),
        None => {
            let embed_s: Option<String> = row.get(7)?;
            embed_s.and_then(|embed| parse_embedding(embed.as_str()).ok())
        }
    };
    if let Some(ref vec) = embed_vec {
        map.insert("embed".into(), json!(vec));
    }
    if let Some(hint) = row.get::<_, Option<String>>(9)? {
        map.insert("embed_hint".into(), json!(hint));
    }

    if let Some(score) = row.get::<_, Option<f64>>(10)? {
        map.insert("score".into(), json!(score));
    }
    if let Some(prob) = row.get::<_, Option<f64>>(11)? {
        map.insert("prob".into(), json!(prob));
    }

    if let Some(created) = row.get::<_, Option<String>>(12)? {
        map.insert("created".into(), json!(created));
    }
    map.insert("updated".into(), json!(row.get::<_, String>(13)?));

    if let Some(agent) = row.get::<_, Option<String>>(14)? {
        map.insert("agent_id".into(), json!(agent));
    }
    if let Some(project) = row.get::<_, Option<String>>(15)? {
        map.insert("project_id".into(), json!(project));
    }
    if let Some(persona) = row.get::<_, Option<String>>(16)? {
        map.insert("persona_id".into(), json!(persona));
    }
    if let Some(text) = row.get::<_, Option<String>>(17)? {
        map.insert("text".into(), json!(text));
    }
    if let Some(durability) = row.get::<_, Option<String>>(18)? {
        map.insert("durability".into(), json!(durability));
    }
    if let Some(trust) = row.get::<_, Option<f64>>(19)? {
        map.insert("trust".into(), json!(trust));
    }
    if let Some(privacy) = row.get::<_, Option<String>>(20)? {
        map.insert("privacy".into(), json!(privacy));
    }
    if let Some(ttl) = row.get::<_, Option<i64>>(21)? {
        map.insert("ttl_s".into(), json!(ttl));
    }

    let keywords_value = row
        .get::<_, Option<String>>(22)?
        .map(|s| split_list(&s))
        .unwrap_or_default();
    if !keywords_value.is_empty() {
        map.insert("keywords".into(), Value::Array(keywords_value));
    }

    if let Some(entities) = parse_json_string(row.get::<_, Option<String>>(23)?) {
        map.insert("entities".into(), entities);
    }
    if let Some(source) = parse_json_string(row.get::<_, Option<String>>(24)?) {
        map.insert("source".into(), source);
    }
    if let Some(links) = parse_json_string(row.get::<_, Option<String>>(25)?) {
        map.insert("links".into(), links);
    }
    if let Some(extra) = parse_json_string(row.get::<_, Option<String>>(26)?) {
        map.insert("extra".into(), extra);
    }

    Ok(Value::Object(map))
}

fn split_list(input: &str) -> Vec<Value> {
    input
        .split(',')
        .map(|part| part.trim())
        .filter(|part| !part.is_empty())
        .map(|part| Value::String(part.to_string()))
        .collect()
}

fn parse_json_string(input: Option<String>) -> Option<Value> {
    input.and_then(|s| serde_json::from_str::<Value>(&s).ok())
}

fn encode_embed_blob(embed: &[f32]) -> Vec<u8> {
    #[cfg(target_endian = "little")]
    {
        bytemuck::cast_slice(embed).to_vec()
    }
    #[cfg(target_endian = "big")]
    {
        let mut bytes = Vec::with_capacity(embed.len() * std::mem::size_of::<f32>());
        for value in embed {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        bytes
    }
}

fn decode_embed_blob(blob: &[u8]) -> Option<Vec<f32>> {
    #[cfg(target_endian = "little")]
    {
        bytemuck::try_cast_slice::<u8, f32>(blob)
            .ok()
            .map(|slice| slice.to_vec())
    }
    #[cfg(target_endian = "big")]
    {
        if blob.len() % std::mem::size_of::<f32>() != 0 {
            return None;
        }
        let mut out = Vec::with_capacity(blob.len() / std::mem::size_of::<f32>());
        for chunk in blob.chunks_exact(std::mem::size_of::<f32>()) {
            let mut buf = [0u8; std::mem::size_of::<f32>()];
            buf.copy_from_slice(chunk);
            out.push(f32::from_le_bytes(buf));
        }
        Some(out)
    }
}

fn parse_embedding(embed_s: &str) -> Result<Vec<f32>> {
    let trimmed = embed_s.trim_matches(['[', ']']);
    if trimmed.is_empty() {
        return Ok(vec![]);
    }
    let values = trimmed
        .split(',')
        .map(|s| s.trim().parse::<f32>())
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(values)
}

fn cosine_sim(a: &[f32], b: &[f32]) -> f32 {
    let mut dot = 0f32;
    let mut na = 0f32;
    let mut nb = 0f32;
    for i in 0..a.len() {
        dot += a[i] * b[i];
        na += a[i] * a[i];
        nb += b[i] * b[i];
    }
    if na == 0f32 || nb == 0f32 {
        0f32
    } else {
        dot / (na.sqrt() * nb.sqrt())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::params;
    use serde_json::json;

    fn setup_conn() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        MemoryStore::migrate(&conn).unwrap();
        conn
    }

    fn make_owned(id: Option<&str>, lane: &str, value: Value) -> MemoryInsertOwned {
        MemoryInsertOwned {
            id: id.map(|s| s.to_string()),
            lane: lane.to_string(),
            kind: None,
            key: None,
            value,
            embed: None,
            embed_hint: None,
            tags: None,
            score: None,
            prob: None,
            agent_id: None,
            project_id: None,
            persona_id: None,
            text: None,
            durability: None,
            trust: None,
            privacy: None,
            ttl_s: None,
            keywords: None,
            entities: None,
            source: None,
            links: None,
            extra: None,
            hash: None,
        }
    }

    #[test]
    fn test_insert_and_get_memory() {
        let conn = setup_conn();
        let store = MemoryStore::new(&conn);
        let insert_owned = MemoryInsertOwned {
            id: None,
            lane: "episodic".to_string(),
            kind: Some("summary".to_string()),
            key: Some("key".to_string()),
            value: serde_json::json!({"text":"hello"}),
            embed: None,
            embed_hint: None,
            tags: Some(vec!["tag1".to_string()]),
            score: Some(0.9),
            prob: Some(0.8),
            agent_id: None,
            project_id: None,
            persona_id: None,
            text: None,
            durability: None,
            trust: None,
            privacy: None,
            ttl_s: None,
            keywords: None,
            entities: None,
            source: None,
            links: None,
            extra: None,
            hash: None,
        };
        let args = insert_owned.to_args();
        let id = store.insert_memory(&args).unwrap();
        let fetched = store.get_memory(&id).unwrap().unwrap();
        assert_eq!(fetched["lane"], "episodic");
    }

    #[test]
    fn test_search_memory_by_embedding_yields_sim() {
        let conn = setup_conn();
        let store = MemoryStore::new(&conn);
        let insert_owned = MemoryInsertOwned {
            id: None,
            lane: "semantic".to_string(),
            kind: Some("fact".to_string()),
            key: Some("key".to_string()),
            value: json!({ "text": "vector memo" }),
            embed: Some(vec![1.0, 0.0]),
            embed_hint: None,
            tags: None,
            score: None,
            prob: None,
            agent_id: None,
            project_id: None,
            persona_id: None,
            text: None,
            durability: None,
            trust: None,
            privacy: None,
            ttl_s: None,
            keywords: None,
            entities: None,
            source: None,
            links: None,
            extra: None,
            hash: None,
        };
        let args = insert_owned.to_args();
        let id = store.insert_memory(&args).unwrap();
        let hits = store
            .search_memory_by_embedding(&[1.0, 0.0], Some("semantic"), 1)
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0]["id"], id);
        assert!(hits[0]["sim"].as_f64().unwrap() > 0.99);
    }

    #[test]
    fn legacy_index_backfills_text_and_prefers_relevant_hits() {
        let conn = setup_conn();
        conn.execute_batch(
            "INSERT INTO memory_records(id,lane,value,text,created,updated) VALUES
             ('older','semantic','{}','common rareword','2020-01-01','2020-01-01'),
             ('newer','semantic','{}','common','2021-01-01','2021-01-01'),
             ('other','semantic','{}','other','2021-01-01','2021-01-01');
             DROP TABLE memory_fts;
             CREATE VIRTUAL TABLE memory_fts USING fts5(id UNINDEXED,lane UNINDEXED,key,value,tags);"
        ).unwrap();
        MemoryStore::migrate(&conn).unwrap();
        MemoryStore::migrate(&conn).unwrap();
        let store = MemoryStore::new(&conn);
        let hits = store.fts_search_memory("which rareword?", None, 3).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0]["id"], "older");
        let best = store
            .select_memory_hybrid(Some("common OR rareword"), None, None, 1)
            .unwrap();
        assert_eq!(best[0]["id"], "older");
    }

    #[test]
    fn test_fts_index_stays_in_sync_on_upsert() {
        let conn = setup_conn();
        let store = MemoryStore::new(&conn);

        let insert_owned = MemoryInsertOwned {
            id: Some("rec-1".to_string()),
            lane: "semantic".to_string(),
            kind: Some("note".to_string()),
            key: Some("key".to_string()),
            value: json!("first note"),
            embed: None,
            embed_hint: None,
            tags: None,
            score: None,
            prob: None,
            agent_id: None,
            project_id: None,
            persona_id: None,
            text: None,
            durability: None,
            trust: None,
            privacy: None,
            ttl_s: None,
            keywords: None,
            entities: None,
            source: None,
            links: None,
            extra: None,
            hash: None,
        };
        let args = insert_owned.to_args();
        let id = store.insert_memory(&args).unwrap();
        assert_eq!(id, "rec-1");

        let hits = store.fts_search_memory("first", None, 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0]["id"], "rec-1");

        for q in [
            "Where is the first note?",
            "first-note: what is it?",
            "first OR absent",
            "\"first note\"",
        ] {
            let hits = store.fts_search_memory(q, Some("semantic"), 10).unwrap();
            assert_eq!(hits[0]["id"], "rec-1");
            let hits = store
                .select_memory_hybrid(Some(q), None, Some("semantic"), 10)
                .unwrap();
            assert_eq!(hits[0]["_fts_hit"], true);
        }
        assert!(store.fts_search_memory("?!", None, 10).unwrap().is_empty());
        assert!(store
            .fts_search_memory("first AND absent", None, 10)
            .unwrap()
            .is_empty());

        let insert_owned = MemoryInsertOwned {
            id: Some("rec-1".to_string()),
            lane: "semantic".to_string(),
            kind: Some("note".to_string()),
            key: Some("key".to_string()),
            value: json!("second memo"),
            embed: None,
            embed_hint: None,
            tags: None,
            score: None,
            prob: None,
            agent_id: None,
            project_id: None,
            persona_id: None,
            text: None,
            durability: None,
            trust: None,
            privacy: None,
            ttl_s: None,
            keywords: None,
            entities: None,
            source: None,
            links: None,
            extra: None,
            hash: None,
        };
        let args_again = insert_owned.to_args();
        let id_again = store.insert_memory(&args_again).unwrap();
        assert_eq!(id_again, "rec-1");

        let old_hits = store.fts_search_memory("first", None, 10).unwrap();
        assert!(old_hits.is_empty());

        let new_hits = store.fts_search_memory("second", None, 10).unwrap();
        assert_eq!(new_hits.len(), 1);
        assert_eq!(new_hits[0]["id"], "rec-1");

        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM memory_fts WHERE id = ?",
                params!["rec-1"],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 1);
    }

    #[test]
    fn list_memory_links_many_respects_per_source_limit() {
        let conn = setup_conn();
        let store = MemoryStore::new(&conn);

        for idx in 0..5 {
            let updated = format!("2024-01-01T00:00:{idx:02}.000Z");
            store
                .insert_memory_link(
                    "seed-a",
                    &format!("dst-a-{idx}"),
                    Some("related"),
                    Some(idx as f64),
                )
                .unwrap();
            conn.execute(
                "UPDATE memory_links SET updated=? WHERE src_id='seed-a' AND dst_id=?",
                params![updated, format!("dst-a-{idx}")],
            )
            .unwrap();
        }
        for idx in 0..3 {
            let updated = format!("2024-01-02T00:00:{idx:02}.000Z");
            store
                .insert_memory_link(
                    "seed-b",
                    &format!("dst-b-{idx}"),
                    Some("related"),
                    Some(idx as f64),
                )
                .unwrap();
            conn.execute(
                "UPDATE memory_links SET updated=? WHERE src_id='seed-b' AND dst_id=?",
                params![updated, format!("dst-b-{idx}")],
            )
            .unwrap();
        }

        let links = store
            .list_memory_links_many(&["seed-a".into(), "seed-b".into()], 2)
            .unwrap();

        let seed_a = links.get("seed-a").expect("seed-a entries");
        assert_eq!(seed_a.len(), 2);
        assert_eq!(seed_a[0]["dst_id"], "dst-a-4");
        assert_eq!(seed_a[1]["dst_id"], "dst-a-3");

        let seed_b = links.get("seed-b").expect("seed-b entries");
        assert_eq!(seed_b.len(), 2);
        assert_eq!(seed_b[0]["dst_id"], "dst-b-2");
        assert_eq!(seed_b[1]["dst_id"], "dst-b-1");
    }

    #[test]
    fn gc_finds_and_removes_expired_records() {
        let conn = setup_conn();
        let store = MemoryStore::new(&conn);
        let mut owned = make_owned(Some("exp-1"), "episodic", json!({"text": "old"}));
        owned.ttl_s = Some(1);
        owned.durability = Some("short".to_string());
        let args = owned.to_args();
        store.insert_memory(&args).unwrap();
        let old_ts = "1970-01-01T00:00:00.000Z";
        conn.execute(
            "UPDATE memory_records SET created=?, updated=? WHERE id='exp-1'",
            params![old_ts, old_ts],
        )
        .unwrap();
        conn.execute(
            "UPDATE memory_fts SET lane=lane WHERE id='exp-1'",
            params![],
        )
        .unwrap();

        let now = DateTime::parse_from_rfc3339("1970-01-01T00:00:05Z")
            .unwrap()
            .with_timezone(&Utc);
        let expired = store.expired_candidates(now, 10).unwrap();
        assert_eq!(expired.len(), 1);
        assert_eq!(expired[0].id, "exp-1");
        match &expired[0].reason {
            MemoryGcReason::TtlExpired { ttl_s, .. } => assert_eq!(*ttl_s, 1),
            other => panic!("unexpected reason: {other:?}"),
        }
        store
            .delete_records(&expired.iter().map(|c| c.id.clone()).collect::<Vec<_>>())
            .unwrap();
        assert!(store.get_memory("exp-1").unwrap().is_none());
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM memory_fts WHERE id='exp-1'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 0);
    }

    #[test]
    fn gc_lane_overflow_returns_oldest_records() {
        let conn = setup_conn();
        let store = MemoryStore::new(&conn);
        for idx in 0..3 {
            let insert_owned = make_owned(
                Some(&format!("lane-{idx}")),
                "episodic",
                json!({"text": idx}),
            );
            store.insert_memory(&insert_owned.to_args()).unwrap();
        }
        let overflow = store.lane_overflow_candidates("episodic", 1, 10).unwrap();
        assert_eq!(overflow.len(), 2);
        assert!(overflow.iter().any(|c| c.id == "lane-0"));
        assert!(overflow.iter().any(|c| c.id == "lane-1"));
        match &overflow[0].reason {
            MemoryGcReason::LaneCap { cap, overflow } => {
                assert_eq!(*cap, 1);
                assert_eq!(*overflow, 2);
            }
            other => panic!("unexpected reason: {other:?}"),
        }
    }

    #[test]
    fn backfill_embed_blobs_populates_missing_rows() {
        let conn = setup_conn();
        let store = MemoryStore::new(&conn);
        let mut owned = make_owned(Some("embed-1"), "semantic", json!({"text": "vec"}));
        owned.embed = Some(vec![0.5, -0.5, 0.25]);
        let args = owned.to_args();
        let id = store.insert_memory(&args).unwrap();
        conn.execute(
            "UPDATE memory_records SET embed_blob = NULL WHERE id = ?",
            params![&id],
        )
        .unwrap();

        let updated = store.backfill_embed_blobs(32).unwrap();
        assert_eq!(updated, 1);

        let blob: Option<Vec<u8>> = conn
            .query_row(
                "SELECT embed_blob FROM memory_records WHERE id = ?",
                params![&id],
                |row| row.get(0),
            )
            .unwrap();
        let blob = blob.expect("embed_blob populated");
        assert_eq!(blob.len(), 3 * std::mem::size_of::<f32>());

        let second = store.backfill_embed_blobs(32).unwrap();
        assert_eq!(second, 0);
    }
}
