//! `tsk login` 之后的一次性自愈：给调用方**自己的** `AIKO_HUB_KEY`。
//!
//! 为什么放在 HUB：MCP 包在用户的 agent 机器上运行，HUB 无法把变量塞回那台机器，
//! `tsk` 登录后必须主动取一次。这条链以前依赖网关登录联动「顺手推送」，网页登录、
//! 历史用户、换账号后经常没有这个变量，`tsk run aiko_hub/oa` 就报「缺少 AIKO_HUB_KEY」。
//!
//! - `POST /v1/auth/tsk-login {username, password}`：口令交给 aiko_hub
//!   `/api/agent/tsk-login` 校验（与 tsk 登录同一份口令，影子过期时回退 OA checkUser），
//!   通过后 HUB 把**该用户自己的** `AIKO_HUB_KEY` 写进其名下变量并回传明文，供 tsk 落本地。
//! - `GET /v1/auth/tsk-key`（Bearer）：按登录态回读自己的 KEY（变量缺失时 404，tsk 重新登录即可）。
//!
//! 两步都只碰调用者自己的变量；口令不落库、不打日志。

use std::sync::Arc;

use axum::extract::State;
use axum::http::HeaderMap;
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::db::db_params;
use super::error::ApiError;
use super::routes::{is_valid_username, now_string};
use super::AppState;

pub const KEY_VAR: &str = "AIKO_HUB_KEY";

#[derive(Deserialize)]
pub struct TskLoginReq {
    pub username: String,
    pub password: String,
}

#[derive(Serialize)]
pub struct TskKeyResp {
    pub ok: bool,
    pub key_var: String,
    pub value: String,
}

/// aiko_hub 侧的校验 / 下发地址（`{aiko_hub}/api/agent/tsk-login`）。
/// 由环境变量 `HUB_LOGIN_PROVISION_URL` 配置；未配置时接口返回 503 并点名这个变量。
fn provision_url() -> Option<String> {
    std::env::var("HUB_LOGIN_PROVISION_URL")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

async fn local_user_id(state: &AppState, username: &str) -> Result<Option<i64>, ApiError> {
    let row = state
        .db
        .query_opt("SELECT id FROM users WHERE username = ?1", db_params![username])
        .await?;
    match row {
        Some(r) => Ok(Some(r.get(0)?)),
        None => Ok(None),
    }
}

async fn stored_key(state: &AppState, uid: i64) -> Result<Option<String>, ApiError> {
    let vars = super::routes::decrypt_user_secrets(state, uid).await?;
    Ok(vars.get(KEY_VAR).cloned().filter(|v| !v.is_empty()))
}

async fn store_key(state: &AppState, uid: i64, value: &str) -> Result<(), ApiError> {
    let (nonce, ct) = super::crypto::encrypt(&state.master_key, value)?;
    state
        .db
        .execute(
            "INSERT INTO secrets(owner_id, key, nonce, ciphertext, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(owner_id, key)
             DO UPDATE SET nonce=excluded.nonce, ciphertext=excluded.ciphertext,
                           updated_at=excluded.updated_at",
            db_params![uid, KEY_VAR, nonce, ct, now_string()],
        )
        .await?;
    Ok(())
}

/// 调 aiko_hub：校验口令并取该用户自己的 KEY 明文。
async fn provision_from_hub(username: &str, password: &str) -> Result<String, ApiError> {
    let Some(url) = provision_url() else {
        return Err(ApiError::new(
            axum::http::StatusCode::SERVICE_UNAVAILABLE,
            "未配置 HUB_LOGIN_PROVISION_URL，无法下发 AIKO_HUB_KEY（请联系管理员）",
        ));
    };
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .danger_accept_invalid_certs(true)
        .build()
        .map_err(|e| ApiError::internal(format!("构造 HTTP 客户端失败: {e}")))?;
    let resp = client
        .post(&url)
        .json(&json!({ "username": username, "password": password }))
        .send()
        .await
        .map_err(|e| {
            ApiError::new(
                axum::http::StatusCode::BAD_GATEWAY,
                format!("aiko_hub 不可达: {e}"),
            )
        })?;
    let status = resp.status().as_u16();
    if status == 401 {
        return Err(ApiError::unauthorized("工号或密码错误"));
    }
    if status == 404 {
        return Err(ApiError::not_found("HUB 中没有该账号，请先在 hub 登录一次"));
    }
    if !(200..300).contains(&status) {
        let text = resp.text().await.unwrap_or_default();
        return Err(ApiError::new(
            axum::http::StatusCode::BAD_GATEWAY,
            format!("aiko_hub 返回 HTTP {status}: {}", text.chars().take(160).collect::<String>()),
        ));
    }
    let body: Value = resp.json().await.map_err(|e| {
        ApiError::new(
            axum::http::StatusCode::BAD_GATEWAY,
            format!("aiko_hub 响应无法解析: {e}"),
        )
    })?;
    body.get("api_key")
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| {
            ApiError::new(
                axum::http::StatusCode::BAD_GATEWAY,
                "aiko_hub 未返回 api_key",
            )
        })
}

/// `POST /v1/auth/tsk-login`。
pub async fn tsk_login(
    State(state): State<Arc<AppState>>,
    Json(req): Json<TskLoginReq>,
) -> Result<Json<TskKeyResp>, ApiError> {
    let username = req.username.trim().to_string();
    if !is_valid_username(&username) {
        return Err(ApiError::bad_request("用户名非法"));
    }
    let uid = local_user_id(&state, &username)
        .await?
        .ok_or_else(|| ApiError::not_found("HUB 中没有该账号，请先在 hub 登录一次"))?;
    let value = provision_from_hub(&username, &req.password).await?;
    store_key(&state, uid, &value).await?;
    Ok(Json(TskKeyResp {
        ok: true,
        key_var: KEY_VAR.into(),
        value,
    }))
}

/// `GET /v1/auth/tsk-key`：回读自己的 KEY（变量缺失时 404）。
pub async fn tsk_key(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<TskKeyResp>, ApiError> {
    let claims = super::auth::require_user(&state, &headers).await?;
    let value = stored_key(&state, claims.sub).await?.ok_or_else(|| {
        ApiError::not_found(format!("你的 {KEY_VAR} 尚未下发，请重新 `tsk login`"))
    })?;
    Ok(Json(TskKeyResp {
        ok: true,
        key_var: KEY_VAR.into(),
        value,
    }))
}
