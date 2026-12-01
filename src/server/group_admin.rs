//! 分组管理员（局部管理员）：把「本组成员上传资源的可见性」下放给普通用户。
//!
//! 两套管理身份互不干扰：
//! - **超级管理员**：`ADMIN_TOKEN`（[`super::admin`]），看全量数据、管分组 / 成员 / 标签 / 设置；
//! - **分组管理员**：普通用户账号 + 一条 `group_admins` 授权，凭**自己的登录会话**
//!   访问 `/v1/group-admin/*`。范围严格收敛到授权分组：只能看到、下载、调整
//!   **管辖分组成员名下**资源的可见性，且可见分组只能落在自己管辖的分组内。
//!
//! 保存可见分组时**保留**当前已授予的其他分组（超级管理员授予的），只增删自己这一部分，
//! 避免局部管理员误删别的部门的可见性；`all`（所有分组可见）在分组管理员显式选择分组后
//! 会被收窄为所选分组 —— 这正是「审查后决定是否对本站开放」的落点。
//!
//! 接口是纯 HTTP + JWT，后续接 skill / CLI 让 agent 参与评审时，同一个账号 token 直接用。

use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};

use crate::shared::{McpManifest, Protocol, Runtime};
use super::auth;
use super::db::{db_params, Db};
use super::error::ApiError;
use super::routes::now_string;
use super::skills;
use super::AppState;

type S = State<Arc<AppState>>;

/// 目前管辖的分组（含成员数，供前端展示）。
#[derive(Serialize)]
pub struct ManagedGroup {
    id: i64,
    name: String,
    description: String,
    users: i64,
}

#[derive(Serialize)]
pub struct MeResp {
    username: String,
    groups: Vec<ManagedGroup>,
}

struct Scope {
    user_id: i64,
    username: String,
    groups: Vec<ManagedGroup>,
}

async fn managed_groups(db: &Db, user_id: i64) -> Result<Vec<ManagedGroup>, ApiError> {
    Ok(db
        .query_map(
            "SELECT g.id, g.name, g.description,
                    (SELECT COUNT(*) FROM user_groups ug WHERE ug.group_id = g.id)
             FROM group_admins ga JOIN groups g ON g.id = ga.group_id
             WHERE ga.user_id = ?1 ORDER BY g.name",
            db_params![user_id],
            |r| {
                Ok(ManagedGroup {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    description: r.get(2)?,
                    users: r.get(3)?,
                })
            },
        )
        .await?)
}

/// 解析并校验「当前用户是分组管理员」；没有任何授权分组时 403。
async fn scope_of(state: &AppState, headers: &HeaderMap) -> Result<Scope, ApiError> {
    let claims = auth::require_user(state, headers).await?;
    let groups = managed_groups(&state.db, claims.sub).await?;
    if groups.is_empty() {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "该账号不是任何分组的分组管理员",
        ));
    }
    Ok(Scope {
        user_id: claims.sub,
        username: claims.username,
        groups,
    })
}

/// 目标用户是否为分组管理员管辖分组中的成员。
async fn in_scope(db: &Db, admin_id: i64, owner_id: i64) -> Result<bool, ApiError> {
    Ok(db
        .query_opt(
            "SELECT 1 FROM user_groups ug JOIN group_admins ga ON ga.group_id = ug.group_id
             WHERE ga.user_id = ?1 AND ug.user_id = ?2 LIMIT 1",
            db_params![admin_id, owner_id],
        )
        .await?
        .is_some())
}

fn scope_group_ids(scope: &Scope) -> Vec<i64> {
    scope.groups.iter().map(|g| g.id).collect()
}

fn out_of_scope() -> ApiError {
    ApiError::not_found("资源不存在，或作者不在你管辖的分组内")
}

// ---------------------------------------------------------------------------
// 基本信息
// ---------------------------------------------------------------------------

pub async fn me(State(state): S, headers: HeaderMap) -> Result<Json<MeResp>, ApiError> {
    let scope = scope_of(&state, &headers).await?;
    Ok(Json(MeResp {
        username: scope.username,
        groups: scope.groups,
    }))
}

// ---------------------------------------------------------------------------
// 技能：列表 / 详情 / 下载 / 可见性
// ---------------------------------------------------------------------------

#[derive(Serialize)]
pub struct GroupAdminSkill {
    owner: String,
    name: String,
    category: String,
    visibility: String,
    group_visibility: String,
    version: String,
    description: String,
    tags: Vec<String>,
    archive_size: i64,
    has_archive: bool,
    updated_at: String,
}

fn parse_tags(raw: &str) -> Vec<String> {
    serde_json::from_str(raw).unwrap_or_default()
}

/// 管辖分组成员名下的全部技能（含私有资源，供审查）。
async fn skills_for(db: &Db, admin_id: i64) -> Result<Vec<GroupAdminSkill>, ApiError> {
    Ok(db
        .query_map(
            "SELECT u.username, s.name, s.category, s.visibility, s.group_visibility,
                    s.version, s.description, s.tags, s.archive_size, s.archive_sha256, s.updated_at
             FROM skills s JOIN users u ON u.id = s.owner_id
             WHERE s.owner_id IN (
                 SELECT ug.user_id FROM user_groups ug
                 WHERE ug.group_id IN (SELECT group_id FROM group_admins WHERE user_id = ?1)
             )
             ORDER BY s.updated_at DESC, s.name",
            db_params![admin_id],
            |r| {
                let tags: String = r.get(7)?;
                let sha: String = r.get(9)?;
                Ok(GroupAdminSkill {
                    owner: r.get(0)?,
                    name: r.get(1)?,
                    category: r.get(2)?,
                    visibility: r.get(3)?,
                    group_visibility: r.get(4)?,
                    version: r.get(5)?,
                    description: r.get(6)?,
                    tags: parse_tags(&tags),
                    archive_size: r.get(8)?,
                    has_archive: !sha.is_empty(),
                    updated_at: r.get(10)?,
                })
            },
        )
        .await?)
}

pub async fn skills_list(State(state): S, headers: HeaderMap) -> Result<Json<Vec<GroupAdminSkill>>, ApiError> {
    let scope = scope_of(&state, &headers).await?;
    Ok(Json(skills_for(&state.db, scope.user_id).await?))
}

#[derive(Serialize)]
pub struct SkillDetail {
    owner: String,
    name: String,
    category: String,
    visibility: String,
    group_visibility: String,
    version: String,
    description: String,
    tags: Vec<String>,
    skill_md: String,
    mcp_dependencies: Vec<String>,
    preferred_tools: Vec<String>,
    archive_size: i64,
    has_archive: bool,
    versions: Vec<String>,
    updated_at: String,
}

#[derive(Deserialize, Default)]
struct SkillMeta {
    #[serde(default)]
    mcp_dependencies: Vec<String>,
    #[serde(default)]
    preferred_tools: Vec<String>,
}

async fn find_skill(db: &Db, owner: &str, name: &str) -> Result<(i64, i64), ApiError> {
    let row = db
        .query_opt(
            "SELECT s.id, s.owner_id FROM skills s JOIN users u ON u.id = s.owner_id
             WHERE u.username = ?1 AND s.name = ?2",
            db_params![owner, name],
        )
        .await?
        .ok_or_else(|| ApiError::not_found("未找到该技能"))?;
    Ok((row.get(0)?, row.get(1)?))
}

pub async fn skill_detail(
    State(state): S,
    headers: HeaderMap,
    Path((owner, name)): Path<(String, String)>,
) -> Result<Json<SkillDetail>, ApiError> {
    let scope = scope_of(&state, &headers).await?;
    let (id, owner_id) = find_skill(&state.db, &owner, &name).await?;
    if !in_scope(&state.db, scope.user_id, owner_id).await? {
        return Err(out_of_scope());
    }
    let row = state
        .db
        .query_row(
            "SELECT s.category, s.visibility, s.group_visibility, s.version, s.description,
                    s.tags, s.skill_md, s.metadata, s.archive_size, s.archive_sha256, s.updated_at
             FROM skills s WHERE s.id = ?1",
            db_params![id],
        )
        .await?;
    let tags_raw: String = row.get(5)?;
    let meta_raw: String = row.get(7)?;
    let meta: SkillMeta = serde_json::from_str(&meta_raw).unwrap_or_default();
    let sha: String = row.get(9)?;
    let versions: Vec<String> = skills::versions_of(&state.db, id)
        .await
        .into_iter()
        .map(|v| v.version)
        .collect();
    Ok(Json(SkillDetail {
        owner,
        name,
        category: row.get(0)?,
        visibility: row.get(1)?,
        group_visibility: row.get(2)?,
        version: row.get(3)?,
        description: row.get(4)?,
        tags: parse_tags(&tags_raw),
        skill_md: row.get(6)?,
        mcp_dependencies: meta.mcp_dependencies,
        preferred_tools: meta.preferred_tools,
        archive_size: row.get(8)?,
        has_archive: !sha.is_empty(),
        versions,
        updated_at: row.get(10)?,
    }))
}

#[derive(Deserialize)]
pub struct VersionQuery {
    version: Option<String>,
}

/// 下载技能压缩体（本地审查用）。可见性校验只看「作者是否在管辖分组内」，
/// 与市场端的 public / group_visibility 无关 —— 分组管理员要能审查私有资源。
pub async fn skill_archive(
    State(state): S,
    headers: HeaderMap,
    Path((owner, name)): Path<(String, String)>,
    Query(q): Query<VersionQuery>,
) -> Result<Response, ApiError> {
    let scope = scope_of(&state, &headers).await?;
    let (id, owner_id) = find_skill(&state.db, &owner, &name).await?;
    if !in_scope(&state.db, scope.user_id, owner_id).await? {
        return Err(out_of_scope());
    }
    let row = state
        .db
        .query_row(
            "SELECT archive_sha256, version FROM skills WHERE id = ?1",
            db_params![id],
        )
        .await?;
    let (mut sha, mut version): (String, String) = (row.get(0)?, row.get(1)?);
    if let Some(ver) = q.version.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
        let r = state
            .db
            .query_opt(
                "SELECT archive_sha256, version FROM skill_versions
                 WHERE skill_id = ?1 AND version = ?2",
                db_params![id, ver],
            )
            .await?
            .ok_or_else(|| ApiError::not_found(format!("版本 {ver} 不存在")))?;
        sha = r.get(0)?;
        version = r.get(1)?;
    }
    if sha.is_empty() {
        return Err(ApiError::not_found("该技能没有压缩体（纯文本裸说明书包）"));
    }
    let path = skills::find_blob(&state, &sha).ok_or_else(|| ApiError::not_found("压缩体文件缺失"))?;
    let bytes =
        std::fs::read(&path).map_err(|e| ApiError::internal(format!("读取压缩体失败: {e}")))?;
    let _ = state
        .db
        .execute(
            "UPDATE skills SET downloads = downloads + 1 WHERE id = ?1",
            db_params![id],
        )
        .await;
    let (ext, mime) = match crate::archive::detect(&bytes) {
        crate::archive::Format::Gzip => ("tar.gz", "application/gzip"),
        _ => ("tar.zst", "application/zstd"),
    };
    let filename = format!("{}-{}.{ext}", name, version);
    Ok((
        [
            (header::CONTENT_TYPE, mime.to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{filename}\""),
            ),
        ],
        bytes,
    )
        .into_response())
}

// ---------------------------------------------------------------------------
// MCP：列表 / 详情 / 可见性
// ---------------------------------------------------------------------------

#[derive(Serialize)]
pub struct GroupAdminMcp {
    owner: String,
    name: String,
    visibility: String,
    group_visibility: String,
    version: String,
    runtime: String,
    protocol: String,
    manifest: McpManifest,
    updated_at: String,
}

/// 管辖分组成员名下的全部 MCP 服务。
async fn mcps_for(db: &Db, admin_id: i64) -> Result<Vec<GroupAdminMcp>, ApiError> {
    let rows = db
        .query_map(
            "SELECT u.username, m.name, m.visibility, m.group_visibility, m.version,
                    m.manifest, m.updated_at
             FROM mcps m JOIN users u ON u.id = m.owner_id
             WHERE m.owner_id IN (
                 SELECT ug.user_id FROM user_groups ug
                 WHERE ug.group_id IN (SELECT group_id FROM group_admins WHERE user_id = ?1)
             )
             ORDER BY m.updated_at DESC, m.name",
            db_params![admin_id],
            |r| {
                Ok((
                    r.get::<String>(0)?,
                    r.get::<String>(1)?,
                    r.get::<String>(2)?,
                    r.get::<String>(3)?,
                    r.get::<String>(4)?,
                    r.get::<String>(5)?,
                    r.get::<String>(6)?,
                ))
            },
        )
        .await?;
    let out = rows
        .into_iter()
        .map(|(owner, name, visibility, group_visibility, version, manifest_json, updated_at)| {
            let manifest: McpManifest = serde_json::from_str(&manifest_json).unwrap_or_else(|_| {
                McpManifest {
                    resource_type: "mcp".into(),
                    name: name.clone(),
                    description: String::new(),
                    version: version.clone(),
                    runtime: Runtime::Remote,
                    protocol: Protocol::Streamable,
                    url: None,
                    command: None,
                    env: Default::default(),
                    headers: Default::default(),
                }
            });
            GroupAdminMcp {
                owner,
                name,
                visibility,
                group_visibility,
                version,
                runtime: manifest.runtime.as_str().to_string(),
                protocol: manifest.protocol.as_str().to_string(),
                manifest,
                updated_at,
            }
        })
        .collect();
    Ok(out)
}

pub async fn mcps_list(State(state): S, headers: HeaderMap) -> Result<Json<Vec<GroupAdminMcp>>, ApiError> {
    let scope = scope_of(&state, &headers).await?;
    Ok(Json(mcps_for(&state.db, scope.user_id).await?))
}

// ---------------------------------------------------------------------------
// 可见性调整
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub struct VisibilityReq {
    /// private / public；缺省表示不改。
    #[serde(default)]
    visibility: Option<String>,
    /// 只允许自己管辖的分组 id；缺省表示不改可见分组。
    #[serde(default)]
    group_ids: Option<Vec<i64>>,
}

fn check_visibility(v: &str) -> Result<(), ApiError> {
    if v == "private" || v == "public" {
        Ok(())
    } else {
        Err(ApiError::bad_request("visibility 只能是 private 或 public"))
    }
}

/// 计算保存后的可见分组。
///
/// - 给了 `group_ids`：调 [`merge_group_visibility`]，只会动自己管辖的那部分；
/// - 没给：保持原值，但**公开发布**必须已经有「只落在管辖分组内」的清单，
///   否则拒绝 —— 防止绕过界面直接调 API 把资源放成 `all` 或别的部门可见。
fn resolve_group_visibility(
    current: &str,
    requested: Option<&[i64]>,
    mine: &[i64],
    visibility: &str,
) -> Result<String, ApiError> {
    match requested {
        Some(ids) => merge_group_visibility(current, ids, mine, visibility),
        None => {
            let current_ids: Vec<i64> = serde_json::from_str(current).unwrap_or_default();
            let safe = !current_ids.is_empty() && current_ids.iter().all(|id| mine.contains(id));
            if visibility == "public" && !safe {
                return Err(ApiError::bad_request(
                    "公开时请指定可见分组（只能选择自己管辖的分组）",
                ));
            }
            Ok(current.to_string())
        }
    }
}

/// 合并可见分组：请求里的 id 必须落在管辖分组内，当前已授予的其他分组原样保留。
/// 当前为 `all` 时按「无非管辖分组」处理，于是显式选择分组即将其收窄为所选集合。
fn merge_group_visibility(
    current: &str,
    requested: &[i64],
    mine: &[i64],
    visibility: &str,
) -> Result<String, ApiError> {
    let mut wanted: Vec<i64> = Vec::new();
    for id in requested {
        if !mine.contains(id) {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "只能把资源开放给自己管辖的分组",
            ));
        }
        if !wanted.contains(id) {
            wanted.push(*id);
        }
    }
    let current_ids: Vec<i64> = serde_json::from_str(current).unwrap_or_default();
    let mut merged = wanted;
    for id in current_ids {
        if !mine.contains(&id) && !merged.contains(&id) {
            merged.push(id);
        }
    }
    if visibility == "public" && merged.is_empty() {
        return Err(ApiError::bad_request("公开时至少选择一个可见分组"));
    }
    merged.sort_unstable();
    serde_json::to_string(&merged).map_err(|e| ApiError::internal(e.to_string()))
}

async fn update_visibility(
    state: &AppState,
    scope: &Scope,
    table: &str,
    id: i64,
    req: &VisibilityReq,
) -> Result<(), ApiError> {
    let sql = format!("SELECT visibility, group_visibility FROM {table} WHERE id = ?1");
    let row = state.db.query_row(&sql, db_params![id]).await?;
    let current_vis: String = row.get(0)?;
    let current_gv: String = row.get(1)?;

    let visibility = req.visibility.clone().unwrap_or(current_vis);
    check_visibility(&visibility)?;
    let group_visibility = resolve_group_visibility(
        &current_gv,
        req.group_ids.as_deref(),
        &scope_group_ids(scope),
        &visibility,
    )?;
    let sql = format!(
        "UPDATE {table} SET visibility = ?1, group_visibility = ?2, updated_at = ?3 WHERE id = ?4"
    );
    state
        .db
        .execute(&sql, db_params![visibility, group_visibility, now_string(), id])
        .await?;
    Ok(())
}

pub async fn skill_patch(
    State(state): S,
    headers: HeaderMap,
    Path((owner, name)): Path<(String, String)>,
    Json(req): Json<VisibilityReq>,
) -> Result<StatusCode, ApiError> {
    let scope = scope_of(&state, &headers).await?;
    let (id, owner_id) = find_skill(&state.db, &owner, &name).await?;
    if !in_scope(&state.db, scope.user_id, owner_id).await? {
        return Err(out_of_scope());
    }
    update_visibility(&state, &scope, "skills", id, &req).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn mcp_patch(
    State(state): S,
    headers: HeaderMap,
    Path((owner, name)): Path<(String, String)>,
    Json(req): Json<VisibilityReq>,
) -> Result<StatusCode, ApiError> {
    let scope = scope_of(&state, &headers).await?;
    let row = state
        .db
        .query_opt(
            "SELECT m.id, m.owner_id FROM mcps m JOIN users u ON u.id = m.owner_id
             WHERE u.username = ?1 AND m.name = ?2",
            db_params![owner, name],
        )
        .await?
        .ok_or_else(|| ApiError::not_found("未找到该 MCP"))?;
    let (id, owner_id): (i64, i64) = (row.get(0)?, row.get(1)?);
    if !in_scope(&state.db, scope.user_id, owner_id).await? {
        return Err(out_of_scope());
    }
    update_visibility(&state, &scope, "mcps", id, &req).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok<T>(r: Result<T, ApiError>) -> T {
        r.map_err(|e| e.message).unwrap()
    }

    #[test]
    fn merge_keeps_out_of_scope_grants() {
        let mine = vec![1, 2];
        // 当前授予 [2, 9]（9 是超级管理员给的），管理员只动自己的 1/2。
        let out = ok(merge_group_visibility("[2,9]", &[1], &mine, "public"));
        assert_eq!(out, "[1,9]");
    }

    #[test]
    fn merge_rejects_foreign_group() {
        let err = merge_group_visibility("[]", &[7], &[1, 2], "public").err().unwrap();
        assert_eq!(err.status, StatusCode::FORBIDDEN);
    }

    #[test]
    fn merge_narrows_all_to_selected() {
        // 当前为 all（默认值），显式选择分组即收窄。
        let out = ok(merge_group_visibility("all", &[2, 1], &[1, 2], "public"));
        assert_eq!(out, "[1,2]");
    }

    #[test]
    fn public_requires_a_group() {
        let err = merge_group_visibility("all", &[], &[1, 2], "public").err().unwrap();
        assert_eq!(err.status, StatusCode::BAD_REQUEST);
        // 私有资源不要求分组。
        let out = ok(merge_group_visibility("[1]", &[], &[1, 2], "private"));
        assert_eq!(out, "[]");
    }

    #[test]
    fn publish_requires_explicit_own_group_list() {
        let mine = vec![1];
        // 不带 group_ids 直接发布：当前是 all → 拒绝，避免绕过界面放成全站可见。
        let err = resolve_group_visibility("all", None, &mine, "public").err().unwrap();
        assert_eq!(err.status, StatusCode::BAD_REQUEST);
        // 当前已是自己管辖的分组 → 保持原样。
        let out = ok(resolve_group_visibility("[1]", None, &mine, "public"));
        assert_eq!(out, "[1]");
        // 当前含别的分组 → 也拒绝。
        assert!(resolve_group_visibility("[1,9]", None, &mine, "public").is_err());
        // 改为私有不需要分组清单。
        let out = ok(resolve_group_visibility("all", None, &mine, "private"));
        assert_eq!(out, "all");
    }

    #[test]
    fn check_visibility_rejects_other_values() {
        assert!(check_visibility("public").is_ok());
        assert!(check_visibility("private").is_ok());
        assert!(check_visibility("all").is_err());
    }

    // ---- 范围隔离：只看得到管辖分组成员的资源 ----

    use crate::server::db::schema;

    async fn fixture() -> (Db, std::path::PathBuf, i64, i64, i64, i64) {
        static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "triskelion-group-admin-{}-{}",
            std::process::id(),
            seq
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Db::connect(None, &dir).await.unwrap();
        schema::init(&db).await.unwrap();

        let q1 = db
            .insert_id(
                "INSERT INTO groups(name, description, created_at) VALUES ('研发一部', '', 't')",
                db_params![],
            )
            .await
            .unwrap();
        let q2 = db
            .insert_id(
                "INSERT INTO groups(name, description, created_at) VALUES ('市场部', '', 't')",
                db_params![],
            )
            .await
            .unwrap();
        let alice = db
            .insert_id(
                "INSERT INTO users(username, password_hash, created_at) VALUES ('alice', '', 't')",
                db_params![],
            )
            .await
            .unwrap();
        let bob = db
            .insert_id(
                "INSERT INTO users(username, password_hash, created_at) VALUES ('bob', '', 't')",
                db_params![],
            )
            .await
            .unwrap();
        let admin = db
            .insert_id(
                "INSERT INTO users(username, password_hash, created_at) VALUES ('ga', '', 't')",
                db_params![],
            )
            .await
            .unwrap();
        db.execute(
            "INSERT INTO user_groups(user_id, group_id) VALUES (?1, ?2), (?3, ?4)",
            db_params![alice, q1, bob, q2],
        )
        .await
        .unwrap();
        db.execute(
            "INSERT INTO group_admins(user_id, group_id, created_at) VALUES (?1, ?2, 't')",
            db_params![admin, q1],
        )
        .await
        .unwrap();
        (db, dir, alice, bob, admin, q1)
    }

    #[tokio::test]
    async fn lists_only_managed_members_resources() {
        let (db, dir, alice, bob, admin, _q1) = fixture().await;
        for (uid, name) in [(alice, "a-skill"), (bob, "b-skill")] {
            db.execute(
                "INSERT INTO skills(owner_id, name, version, updated_at) VALUES (?1, ?2, '0.1.0', 't')",
                db_params![uid, name],
            )
            .await
            .unwrap();
            db.execute(
                "INSERT INTO mcps(owner_id, name, version, manifest, updated_at)
                 VALUES (?1, ?2, '0.1.0', '{}', 't')",
                db_params![uid, name],
            )
            .await
            .unwrap();
        }
        let skills = ok(skills_for(&db, admin).await);
        assert_eq!(skills.len(), 1);
        assert_eq!(skills[0].owner, "alice");
        assert!(ok(in_scope(&db, admin, alice).await));
        assert!(!ok(in_scope(&db, admin, bob).await));

        let mcps = ok(mcps_for(&db, admin).await);
        assert_eq!(mcps.len(), 1);
        assert_eq!(mcps[0].owner, "alice");
        std::fs::remove_dir_all(dir).ok();
    }

    #[tokio::test]
    async fn managed_groups_include_member_counts() {
        let (db, dir, _alice, _bob, admin, q1) = fixture().await;
        let groups = ok(managed_groups(&db, admin).await);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].id, q1);
        assert_eq!(groups[0].name, "研发一部");
        assert_eq!(groups[0].users, 1);
        // 非分组管理员看不到任何管辖分组（上层据此返回 403）。
        let none = ok(managed_groups(&db, _bob).await);
        assert!(none.is_empty());
        std::fs::remove_dir_all(dir).ok();
    }
}
