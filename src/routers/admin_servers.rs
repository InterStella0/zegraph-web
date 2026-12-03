use poem::web::Data;
use poem_openapi::payload::Json;
use poem_openapi::OpenApi;
use poem_openapi::param::{Path, Query};
use uuid::Uuid;

use crate::core::storage::image_ext_from_content_type;
use crate::core::utils::*;
use crate::{or_ise, or_rollback, require, response, AppData};
use crate::api_models::common::*;
use crate::models::admins::*;
use crate::api_models::admins::*;
use crate::routers::ApiTags;

pub struct AdminServersApi;

const VALID_COOLDOWN_TYPES: &[&str] = &["unknown", "datetime", "map_count"];


#[OpenApi(tag = "ApiTags::AdminServers")]
impl AdminServersApi {

    /// List every community with its server count. Requires the `superuser` role.
    #[oai(path = "/admin/communities", method = "get")]
    async fn list_communities(
        &self,
        Data(data): Data<&AppData>,
        TokenBearer(user_token): TokenBearer,
    ) -> Response<Vec<AdminCommunity>> {
        require!(check_superuser(data, user_token.id).await, "Unauthorized", ErrorCode::Forbidden);

        struct DbRow {
            community_id: Uuid,
            community_name: Option<String>,
            community_shorten_name: Option<String>,
            community_icon_url: Option<String>,
            server_count: Option<i64>,
        }

        let rows = or_ise!(sqlx::query_as!(
            DbRow,
            r#"
            SELECT c.community_id, c.community_name, c.community_shorten_name, c.community_icon_url,
                   COUNT(s.server_id) AS server_count
            FROM community c
            LEFT JOIN server s ON s.community_id = c.community_id
            GROUP BY c.community_id
            ORDER BY c.community_name NULLS LAST
            "#
        )
        .fetch_all(&*data.pool)
        .await, e => "Failed to list communities: {}", e);

        response!(ok rows.into_iter().map(|r| AdminCommunity {
            id: r.community_id.to_string(),
            name: r.community_name,
            shorten_name: r.community_shorten_name,
            icon_url: r.community_icon_url,
            server_count: r.server_count.unwrap_or(0),
        }).collect())
    }

    /// Create a new community. Requires the `superuser` role.
    #[oai(path = "/admin/communities", method = "post")]
    async fn create_community(
        &self,
        Data(data): Data<&AppData>,
        TokenBearer(user_token): TokenBearer,
        Json(payload): Json<CreateCommunityPayload>,
    ) -> Response<AdminCommunity> {
        require!(check_superuser(data, user_token.id).await, "Unauthorized", ErrorCode::Forbidden);
        if payload.name.trim().is_empty() {
            return response!(err "Name is required", ErrorCode::BadRequest);
        }
        if let Some(ref s) = payload.shorten_name {
            if s.len() > 20 {
                return response!(err "Short name must be 20 characters or fewer", ErrorCode::BadRequest);
            }
        }

        let row = or_ise!(sqlx::query!(
            r#"
            INSERT INTO community (community_name, community_shorten_name, community_icon_url)
            VALUES ($1, $2, $3)
            RETURNING community_id
            "#,
            payload.name,
            payload.shorten_name,
            payload.icon_url,
        )
        .fetch_one(&*data.pool)
        .await, e => "Failed to create community: {}", e);

        response!(ok AdminCommunity {
            id: row.community_id.to_string(),
            name: Some(payload.name),
            shorten_name: payload.shorten_name,
            icon_url: payload.icon_url,
            server_count: 0,
        })
    }

    /// Update a community's name/short name/icon URL. Requires the `superuser` role.
    #[oai(path = "/admin/communities/:id", method = "put")]
    async fn update_community(
        &self,
        Data(data): Data<&AppData>,
        TokenBearer(user_token): TokenBearer,
        Path(id): Path<String>,
        Json(payload): Json<UpdateCommunityPayload>,
    ) -> Response<AdminCommunity> {
        require!(check_superuser(data, user_token.id).await, "Unauthorized", ErrorCode::Forbidden);
        let id = match Uuid::parse_str(&id) {
            Ok(u) => u,
            Err(_) => return response!(err "Invalid community ID", ErrorCode::BadRequest),
        };
        if let Some(ref s) = payload.shorten_name {
            if s.len() > 20 {
                return response!(err "Short name must be 20 characters or fewer", ErrorCode::BadRequest);
            }
        }

        struct DbRow {
            community_id: Uuid,
            community_name: Option<String>,
            community_shorten_name: Option<String>,
            community_icon_url: Option<String>,
        }

        let Some(row) = or_ise!(sqlx::query_as!(
            DbRow,
            r#"
            UPDATE community SET
                community_name         = COALESCE($2, community_name),
                community_shorten_name = CASE WHEN $3 THEN $4 ELSE community_shorten_name END,
                community_icon_url     = CASE WHEN $5 THEN $6 ELSE community_icon_url END
            WHERE community_id = $1
            RETURNING community_id, community_name, community_shorten_name, community_icon_url
            "#,
            id,
            payload.name,
            payload.shorten_name.is_some(),
            payload.shorten_name,
            payload.icon_url.is_some(),
            payload.icon_url,
        )
        .fetch_optional(&*data.pool)
        .await, e => "Failed to update community: {}", e) else {
            return response!(err "Community not found", ErrorCode::NotFound);
        };

        let server_count = sqlx::query_scalar!(
            "SELECT COUNT(*) FROM server WHERE community_id = $1",
            id
        )
        .fetch_one(&*data.pool)
        .await
        .unwrap_or(Some(0))
        .unwrap_or(0);

        response!(ok AdminCommunity {
            id: row.community_id.to_string(),
            name: row.community_name,
            shorten_name: row.community_shorten_name,
            icon_url: row.community_icon_url,
            server_count,
        })
    }

    /// Upload or replace a community's icon image.
    ///
    /// Requires the `superuser` role. Multipart form with an `icon` field (PNG, WebP or JPEG).
    /// Deletes the previous icon if one existed.
    #[oai(path = "/admin/communities/:id/icon", method = "post")]
    async fn upload_community_icon(
        &self,
        Data(data): Data<&AppData>,
        TokenBearer(user_token): TokenBearer,
        Path(id): Path<String>,
        multipart: poem::web::Multipart,
    ) -> Response<AdminCommunity> {
        require!(check_superuser(data, user_token.id).await, "Unauthorized", ErrorCode::Forbidden);
        let id = match Uuid::parse_str(&id) {
            Ok(u) => u,
            Err(_) => return response!(err "Invalid community ID", ErrorCode::BadRequest),
        };

        let Some(existing_icon_url) = or_ise!(sqlx::query_scalar!(
            "SELECT community_icon_url FROM community WHERE community_id = $1",
            id
        )
        .fetch_optional(&*data.pool)
        .await, e => "Failed to look up community: {}", e) else {
            return response!(err "Community not found", ErrorCode::NotFound);
        };

        let mut multipart = multipart;
        let mut icon_data: Option<(Vec<u8>, String)> = None;

        while let Ok(Some(field)) = multipart.next_field().await {
            if field.name().map(|n| n == "icon").unwrap_or(false) {
                let content_type = field.content_type()
                    .map(|ct| ct.to_string())
                    .unwrap_or_default();
                let Some(ext) = image_ext_from_content_type(&content_type) else {
                    return response!(err "Icon must be a PNG, WebP or JPEG image", ErrorCode::BadRequest);
                };
                match field.bytes().await {
                    Ok(bytes) => icon_data = Some((bytes.to_vec(), ext.to_string())),
                    Err(e) => {
                        tracing::error!("Failed to read community icon upload: {}", e);
                        return response!(err "Failed to read icon upload", ErrorCode::BadRequest);
                    }
                }
            }
        }

        let Some((icon_bytes, ext)) = icon_data else {
            return response!(err "Missing icon field", ErrorCode::BadRequest);
        };

        let icon_url = or_ise!(data.community_storage.store_icon(&id.to_string(), &ext, &icon_bytes).await, e => "Failed to store community icon: {}", e);

        if let Some(old_icon) = existing_icon_url {
            match data.community_storage.delete_previous_icon(&id.to_string(), &old_icon, &ext).await {
                Ok(true) => (),
                Ok(false) => tracing::debug!("Kept previous community icon {}: same key as the new upload, or not ours", old_icon),
                Err(e) => tracing::warn!("Failed to delete previous community icon: {}", e),
            }
        }

        struct DbRow {
            community_id: Uuid,
            community_name: Option<String>,
            community_shorten_name: Option<String>,
            community_icon_url: Option<String>,
        }

        let Some(row) = or_ise!(sqlx::query_as!(
            DbRow,
            r#"
            UPDATE community SET community_icon_url = $2
            WHERE community_id = $1
            RETURNING community_id, community_name, community_shorten_name, community_icon_url
            "#,
            id,
            icon_url,
        )
        .fetch_optional(&*data.pool)
        .await, e => "Failed to update community icon: {}", e) else {
            return response!(err "Community not found", ErrorCode::NotFound);
        };

        let server_count = sqlx::query_scalar!(
            "SELECT COUNT(*) FROM server WHERE community_id = $1",
            id
        )
        .fetch_one(&*data.pool)
        .await
        .unwrap_or(Some(0))
        .unwrap_or(0);

        response!(ok AdminCommunity {
            id: row.community_id.to_string(),
            name: row.community_name,
            shorten_name: row.community_shorten_name,
            icon_url: row.community_icon_url,
            server_count,
        })
    }

    /// Delete a community and its icon. Requires the `superuser` role.
    ///
    /// Does not delete the community's servers; they are left with no community assigned.
    #[oai(path = "/admin/communities/:id", method = "delete")]
    async fn delete_community(
        &self,
        Data(data): Data<&AppData>,
        TokenBearer(user_token): TokenBearer,
        Path(id): Path<String>,
    ) -> Response<bool> {
        require!(check_superuser(data, user_token.id).await, "Unauthorized", ErrorCode::Forbidden);
        let id = match Uuid::parse_str(&id) {
            Ok(u) => u,
            Err(_) => return response!(err "Invalid community ID", ErrorCode::BadRequest),
        };

        if let Ok(Some(icon_url)) = sqlx::query_scalar!(
            "SELECT community_icon_url FROM community WHERE community_id = $1",
            id
        )
        .fetch_optional(&*data.pool)
        .await
        {
            if let Some(icon_url) = icon_url {
                if let Err(e) = data.community_storage.delete_icon(&id.to_string(), &icon_url).await {
                    tracing::warn!("Failed to delete community icon on community delete: {}", e);
                }
            }
        }

        let result = or_ise!(sqlx::query!("DELETE FROM community WHERE community_id = $1", id)
            .execute(&*data.pool)
            .await, e => "Failed to delete community: {}", e);

        if result.rows_affected() == 0 {
            return response!(err "Community not found", ErrorCode::NotFound);
        }
        response!(ok true)
    }

    /// List the scraper's tracked IP:port entries and their cooldown behavior.
    ///
    /// Requires the `superuser` role. This configures the separate, unpublished data scraper,
    /// not the servers exposed by this API.
    #[oai(path = "/admin/server-browsers", method = "get")]
    async fn list_server_browsers(
        &self,
        Data(data): Data<&AppData>,
        TokenBearer(user_token): TokenBearer,
    ) -> Response<Vec<AdminServerBrowser>> {
        require!(check_superuser(data, user_token.id).await, "Unauthorized", ErrorCode::Forbidden);

        let rows = or_ise!(sqlx::query!(
            "SELECT ip, port, tracking, cooldown_type FROM server_browser ORDER BY ip, port"
        )
        .fetch_all(&*data.pool)
        .await, e => "Failed to list server_browsers: {}", e);

        response!(ok rows.into_iter().map(|r| AdminServerBrowser {
            ip: r.ip,
            port: r.port,
            tracking: r.tracking,
            cooldown_type: r.cooldown_type,
        }).collect())
    }

    /// Add (or update, on IP:port conflict) a scraper tracking entry.
    ///
    /// Requires the `superuser` role. `cooldown_type` must be `unknown`, `datetime` or
    /// `map_count`.
    #[oai(path = "/admin/server-browsers", method = "post")]
    async fn create_server_browser(
        &self,
        Data(data): Data<&AppData>,
        TokenBearer(user_token): TokenBearer,
        Json(payload): Json<CreateServerBrowserPayload>,
    ) -> Response<AdminServerBrowser> {
        require!(check_superuser(data, user_token.id).await, "Unauthorized", ErrorCode::Forbidden);
        if payload.ip.trim().is_empty() {
            return response!(err "IP is required", ErrorCode::BadRequest);
        }
        let cooldown_type = payload.cooldown_type.unwrap_or_else(|| "unknown".to_string());
        if !VALID_COOLDOWN_TYPES.contains(&cooldown_type.as_str()) {
            return response!(err "cooldown_type must be unknown, datetime, or map_count", ErrorCode::BadRequest);
        }
        let tracking = payload.tracking.unwrap_or(true);

        let row = or_ise!(sqlx::query!(
            r#"
            INSERT INTO server_browser (ip, port, tracking, cooldown_type)
            VALUES ($1, $2, $3, $4)
            ON CONFLICT (ip, port) DO UPDATE
                SET tracking = EXCLUDED.tracking, cooldown_type = EXCLUDED.cooldown_type
            RETURNING ip, port, tracking, cooldown_type
            "#,
            payload.ip,
            payload.port,
            tracking,
            cooldown_type,
        )
        .fetch_one(&*data.pool)
        .await, e => "Failed to create server_browser: {}", e);

        response!(ok AdminServerBrowser {
            ip: row.ip,
            port: row.port,
            tracking: row.tracking,
            cooldown_type: row.cooldown_type,
        })
    }

    /// Update a scraper tracking entry's `tracking`/`cooldown_type` flags, identified by
    /// `ip`+`port` query params. Requires the `superuser` role.
    #[oai(path = "/admin/server-browsers", method = "put")]
    async fn update_server_browser(
        &self,
        Data(data): Data<&AppData>,
        TokenBearer(user_token): TokenBearer,
        Query(ip): Query<String>,
        Query(port): Query<i16>,
        Json(payload): Json<UpdateServerBrowserPayload>,
    ) -> Response<AdminServerBrowser> {
        require!(check_superuser(data, user_token.id).await, "Unauthorized", ErrorCode::Forbidden);
        if let Some(ref ct) = payload.cooldown_type {
            if !VALID_COOLDOWN_TYPES.contains(&ct.as_str()) {
                return response!(err "cooldown_type must be unknown, datetime, or map_count", ErrorCode::BadRequest);
            }
        }

        let Some(row) = or_ise!(sqlx::query!(
            r#"
            UPDATE server_browser SET
                tracking     = COALESCE($3, tracking),
                cooldown_type = COALESCE($4, cooldown_type)
            WHERE ip = $1 AND port = $2
            RETURNING ip, port, tracking, cooldown_type
            "#,
            ip,
            port,
            payload.tracking,
            payload.cooldown_type,
        )
        .fetch_optional(&*data.pool)
        .await, e => "Failed to update server_browser: {}", e) else {
            return response!(err "Entry not found", ErrorCode::NotFound);
        };

        response!(ok AdminServerBrowser {
            ip: row.ip,
            port: row.port,
            tracking: row.tracking,
            cooldown_type: row.cooldown_type,
        })
    }

    /// Remove a scraper tracking entry, identified by `ip`+`port` query params. Requires the
    /// `superuser` role.
    #[oai(path = "/admin/server-browsers", method = "delete")]
    async fn delete_server_browser(
        &self,
        Data(data): Data<&AppData>,
        TokenBearer(user_token): TokenBearer,
        Query(ip): Query<String>,
        Query(port): Query<i16>,
    ) -> Response<bool> {
        require!(check_superuser(data, user_token.id).await, "Unauthorized", ErrorCode::Forbidden);

        let result = or_ise!(sqlx::query!(
            "DELETE FROM server_browser WHERE ip = $1 AND port = $2",
            ip,
            port,
        )
        .execute(&*data.pool)
        .await, e => "Failed to delete server_browser: {}", e);

        if result.rows_affected() == 0 {
            return response!(err "Entry not found", ErrorCode::NotFound);
        }
        response!(ok true)
    }

    /// List every tracked server with its full admin-only metadata. Requires the `superuser`
    /// role.
    #[oai(path = "/admin/servers-list", method = "get")]
    async fn list_servers_admin(
        &self,
        Data(data): Data<&AppData>,
        TokenBearer(user_token): TokenBearer,
    ) -> Response<Vec<AdminServer>> {
        require!(check_superuser(data, user_token.id).await, "Unauthorized", ErrorCode::Forbidden);

        let rows = or_ise!(sqlx::query_as!(
            AdminServerRow,
            r#"
            SELECT s.server_id, s.server_name, s.server_fullname, s.server_ip, s.server_port,
                   s.community_id, s.online, s.readable_link, s.external_source_url,
                   sm.server_website, sm.server_discord_link, sm.server_source,
                   sm.timezone, sm.game, sm.source_by_id
            FROM server s
            LEFT JOIN server_metadata sm ON sm.server_id = s.server_id
            ORDER BY s.server_fullname NULLS LAST, s.server_name NULLS LAST
            "#
        )
        .fetch_all(&*data.pool)
        .await, e => "Failed to list servers: {}", e);

        response!(ok rows.into_iter().map(Into::into).collect())
    }

    /// Rename a server, change its public readable link (used in vanity URLs), or set the link
    /// its external playtime source is credited with.
    ///
    /// Requires the `superuser` role. `readable_link` must be 20 characters or fewer and unique.
    /// `external_source_url` must be an http(s) URL; `{player_id}` in it is replaced per player.
    /// An empty string clears either field; omitting it leaves it unchanged.
    #[oai(path = "/admin/servers-list/:server_id", method = "put")]
    async fn update_server_admin(
        &self,
        Data(data): Data<&AppData>,
        TokenBearer(user_token): TokenBearer,
        Path(server_id): Path<String>,
        Json(payload): Json<UpdateServerPayload>,
    ) -> Response<AdminServer> {
        require!(check_superuser(data, user_token.id).await, "Unauthorized", ErrorCode::Forbidden);

        let readable_link = payload.readable_link.as_ref().map(|l| l.trim().to_string());
        if let Some(link) = &readable_link {
            if link.len() > 20 {
                return response!(err "Readable link must be 20 characters or fewer", ErrorCode::BadRequest);
            }
        }
        let set_readable_link = readable_link.is_some();
        let readable_link = readable_link.filter(|l| !l.is_empty());

        let external_source_url = payload.external_source_url.as_ref().map(|u| u.trim().to_string());
        if let Some(url) = external_source_url.as_deref().filter(|u| !str::is_empty(u)) {
            if !(url.starts_with("https://") || url.starts_with("http://")) {
                return response!(err "External source URL must start with http:// or https://", ErrorCode::BadRequest);
            }
        }
        let set_external_source_url = external_source_url.is_some();
        let external_source_url = external_source_url.filter(|u| !str::is_empty(u));

        let row = match sqlx::query_as!(
            AdminServerRow,
            r#"
            WITH updated AS (
                UPDATE server SET
                    server_name   = COALESCE($2, server_name),
                    readable_link = CASE WHEN $3 THEN $4 ELSE readable_link END,
                    external_source_url = CASE WHEN $5 THEN $6 ELSE external_source_url END
                WHERE server_id = $1
                RETURNING server_id, server_name, server_fullname, server_ip, server_port,
                          community_id, online, readable_link, external_source_url
            )
            SELECT u.server_id AS "server_id!", u.server_name, u.server_fullname, u.server_ip, u.server_port,
                   u.community_id, u.online, u.readable_link, u.external_source_url,
                   sm.server_website, sm.server_discord_link, sm.server_source,
                   sm.timezone, sm.game, sm.source_by_id
            FROM updated u
            LEFT JOIN server_metadata sm ON sm.server_id = u.server_id
            "#,
            server_id,
            payload.server_name,
            set_readable_link,
            readable_link,
            set_external_source_url,
            external_source_url,
        )
        .fetch_optional(&*data.pool)
        .await
        {
            Ok(Some(r)) => r,
            Ok(None) => return response!(err "Server not found", ErrorCode::NotFound),
            Err(e) => {
                if e.as_database_error().is_some_and(|d| d.is_unique_violation()) {
                    return response!(err "That readable link is already in use", ErrorCode::BadRequest);
                }
                tracing::error!("Failed to update server: {}", e);
                return response!(internal_server_error);
            }
        };

        response!(ok row.into())
    }

    /// Move a server to a new IP:port, keeping its ID and all its data. Requires the `superuser`
    /// role.
    ///
    /// The new address gets a tracked `server_browser` entry (the existing one, or a copy of the old
    /// entry's settings) and the old entry is kept with tracking off. The scraper picks the new address up
    /// on its next server list pass (a few minutes). Rejected for a server with no `server_browser`
    /// entry at either address, since its address comes from its source and would be overwritten.
    #[oai(path = "/admin/servers-list/:server_id/address", method = "put")]
    async fn move_server_address(
        &self,
        Data(data): Data<&AppData>,
        TokenBearer(user_token): TokenBearer,
        Path(server_id): Path<String>,
        Json(payload): Json<MoveServerAddressPayload>,
    ) -> Response<AdminServer> {
        require!(check_superuser(data, user_token.id).await, "Unauthorized", ErrorCode::Forbidden);
        let ip = payload.ip.trim().to_string();
        if ip.is_empty() {
            return response!(err "IP is required", ErrorCode::BadRequest);
        }
        if payload.port < 1 {
            return response!(err "Port must be between 1 and 32767", ErrorCode::BadRequest);
        }
        let port = payload.port;

        let mut tx = or_ise!(data.pool.begin().await, e => "Failed to start transaction: {}", e);

        let Some(current) = or_rollback!(tx, sqlx::query!(
            "SELECT server_ip, server_port, readable_link FROM server WHERE server_id = $1 FOR UPDATE",
            server_id,
        )
        .fetch_optional(&mut *tx)
        .await, e => "Failed to load server: {}", e) else {
            let _ = tx.rollback().await;
            return response!(err "Server not found", ErrorCode::NotFound);
        };

        let taken_by = or_rollback!(tx, sqlx::query_scalar!(
            "SELECT server_id FROM server WHERE server_ip = $1 AND server_port = $2 AND server_id <> $3",
            ip,
            i32::from(port),
            server_id,
        )
        .fetch_optional(&mut *tx)
        .await, e => "Failed to check address: {}", e);
        if let Some(other) = taken_by {
            let _ = tx.rollback().await;
            return response!(err &format!("{ip}:{port} already belongs to server {other}"), ErrorCode::BadRequest);
        }

        let old_ip = current.server_ip.unwrap_or_default();
        let old_port = current.server_port.and_then(|p| i16::try_from(p).ok()).unwrap_or(0);
        let moving = (old_ip.as_str(), old_port) != (ip.as_str(), port);

        let has_new = or_rollback!(tx, sqlx::query_scalar!(
            r#"SELECT EXISTS(SELECT 1 FROM server_browser WHERE ip = $1 AND port = $2) AS "exists!""#,
            ip,
            port,
        )
        .fetch_one(&mut *tx)
        .await, e => "Failed to check server_browser: {}", e);

        if has_new {
            or_rollback!(tx, sqlx::query!(
                "UPDATE server_browser SET tracking = TRUE, failed_counter = 0 WHERE ip = $1 AND port = $2",
                ip,
                port,
            )
            .execute(&mut *tx)
            .await, e => "Failed to update server_browser entry: {}", e);
        } else {
            let added = or_rollback!(tx, sqlx::query!(
                r#"
                INSERT INTO server_browser (ip, port, tracking, aggressive, failed_counter, cooldown_type)
                SELECT $3, $4, TRUE, aggressive, 0, cooldown_type
                FROM server_browser WHERE ip = $1 AND port = $2
                "#,
                old_ip,
                old_port,
                ip,
                port,
            )
            .execute(&mut *tx)
            .await, e => "Failed to add server_browser entry: {}", e);
            if added.rows_affected() == 0 {
                let _ = tx.rollback().await;
                return response!(
                    err "This server has no server browser entry, its address comes from its source",
                    ErrorCode::BadRequest
                );
            }
        }

        if moving {
            or_rollback!(tx, sqlx::query!(
                "UPDATE server_browser SET tracking = FALSE WHERE ip = $1 AND port = $2",
                old_ip,
                old_port,
            )
            .execute(&mut *tx)
            .await, e => "Failed to stop tracking the old server_browser entry: {}", e);
        }

        or_rollback!(tx, sqlx::query!(
            "UPDATE server SET server_ip = $2, server_port = $3 WHERE server_id = $1",
            server_id,
            ip,
            i32::from(port),
        )
        .execute(&mut *tx)
        .await, e => "Failed to move server: {}", e);

        let row = or_rollback!(tx, sqlx::query_as!(
            AdminServerRow,
            r#"
            SELECT s.server_id, s.server_name, s.server_fullname, s.server_ip, s.server_port,
                   s.community_id, s.online, s.readable_link, s.external_source_url,
                   sm.server_website, sm.server_discord_link, sm.server_source,
                   sm.timezone, sm.game, sm.source_by_id
            FROM server s
            LEFT JOIN server_metadata sm ON sm.server_id = s.server_id
            WHERE s.server_id = $1
            "#,
            server_id,
        )
        .fetch_one(&mut *tx)
        .await, e => "Failed to reload server: {}", e);

        or_ise!(tx.commit().await, e => "Failed to commit address move: {}", e);

        drop_cached_response(&data.cache, &format!("find_server_detail:{server_id}")).await;
        if let Some(link) = current.readable_link {
            drop_cached_response(&data.cache, &format!("find_server_detail:{link}")).await;
        }
        if moving {
            tracing::info!("Server {server_id} moved {old_ip}:{old_port} -> {ip}:{port}");
        }

        response!(ok row.into())
    }

    /// Assign or clear a server's community. Requires the `superuser` role.
    #[oai(path = "/admin/servers-list/:server_id/community", method = "put")]
    async fn set_server_community(
        &self,
        Data(data): Data<&AppData>,
        TokenBearer(user_token): TokenBearer,
        Path(server_id): Path<String>,
        Json(payload): Json<SetServerCommunityPayload>,
    ) -> Response<AdminServer> {
        require!(check_superuser(data, user_token.id).await, "Unauthorized", ErrorCode::Forbidden);

        let community_id: Option<Uuid> = match payload.community_id.as_deref() {
            Some(id) if !id.is_empty() => match Uuid::parse_str(id) {
                Ok(u) => Some(u),
                Err(_) => return response!(err "Invalid community_id", ErrorCode::BadRequest),
            },
            _ => None,
        };

        let Some(row) = or_ise!(sqlx::query_as!(
            AdminServerRow,
            r#"
            WITH updated AS (
                UPDATE server SET community_id = $2
                WHERE server_id = $1
                RETURNING server_id, server_name, server_fullname, server_ip, server_port,
                          community_id, online, readable_link, external_source_url
            )
            SELECT u.server_id AS "server_id!", u.server_name, u.server_fullname, u.server_ip, u.server_port,
                   u.community_id, u.online, u.readable_link, u.external_source_url,
                   sm.server_website, sm.server_discord_link, sm.server_source,
                   sm.timezone, sm.game, sm.source_by_id
            FROM updated u
            LEFT JOIN server_metadata sm ON sm.server_id = u.server_id
            "#,
            server_id,
            community_id,
        )
        .fetch_optional(&*data.pool)
        .await, e => "Failed to set server community: {}", e) else {
            return response!(err "Server not found", ErrorCode::NotFound);
        };

        response!(ok row.into())
    }

    /// Update (or create, if absent) a server's metadata: website, Discord link, source, time
    /// zone and game type. Requires the `superuser` role.
    #[oai(path = "/admin/servers-list/:server_id/metadata", method = "put")]
    async fn update_server_metadata(
        &self,
        Data(data): Data<&AppData>,
        TokenBearer(user_token): TokenBearer,
        Path(server_id): Path<String>,
        Json(payload): Json<UpdateServerMetadataPayload>,
    ) -> Response<AdminServer> {
        require!(check_superuser(data, user_token.id).await, "Unauthorized", ErrorCode::Forbidden);
        if let Some(ref g) = payload.game {
            if !GAME_TYPES.contains(&g.as_str()) {
                return response!(err "Invalid game type", ErrorCode::BadRequest);
            }
        }
        if let Some(tz) = payload.timezone.as_deref().filter(|tz| !tz.is_empty()) {
            let valid = or_ise!(sqlx::query_scalar!(
                r#"SELECT EXISTS(SELECT 1 FROM pg_timezone_names WHERE name = $1) AS "valid!""#,
                tz,
            )
            .fetch_one(&*data.pool)
            .await, e => "Failed to validate timezone: {}", e);
            if !valid {
                return response!(err "Invalid timezone", ErrorCode::BadRequest);
            }
        }

        let mut tx = or_ise!(data.pool.begin().await, e => "Failed to start transaction: {}", e);

        let exists = or_rollback!(tx, sqlx::query_scalar!(
            "SELECT 1 FROM server WHERE server_id = $1",
            server_id,
        )
        .fetch_optional(&mut *tx)
        .await, e => "Failed to check server existence: {}", e).is_some();
        if !exists {
            let _ = tx.rollback().await;
            return response!(err "Server not found", ErrorCode::NotFound);
        }

        let updated = or_rollback!(tx, sqlx::query!(
            r#"
            UPDATE server_metadata SET
                server_website      = CASE WHEN $2 THEN $3 ELSE server_website END,
                server_discord_link = CASE WHEN $4 THEN $5 ELSE server_discord_link END,
                server_source       = CASE WHEN $6 THEN $7 ELSE server_source END,
                timezone            = CASE WHEN $8 THEN $9 ELSE timezone END,
                game                = COALESCE($10, game),
                source_by_id        = COALESCE($11, source_by_id)
            WHERE server_id = $1
            "#,
            server_id,
            payload.server_website.is_some(),
            payload.server_website,
            payload.server_discord_link.is_some(),
            payload.server_discord_link,
            payload.server_source.is_some(),
            payload.server_source,
            payload.timezone.is_some(),
            payload.timezone,
            payload.game,
            payload.source_by_id,
        )
        .execute(&mut *tx)
        .await, e => "Failed to update server_metadata: {}", e);

        if updated.rows_affected() == 0 {
            or_rollback!(tx, sqlx::query!(
                r#"
                INSERT INTO server_metadata
                    (server_id, server_website, server_discord_link, server_source,
                     timezone, game, source_by_id)
                VALUES ($1, $2, $3, $4, $5, COALESCE($6, '730_cs2'), COALESCE($7, FALSE))
                "#,
                server_id,
                payload.server_website,
                payload.server_discord_link,
                payload.server_source,
                payload.timezone,
                payload.game,
                payload.source_by_id,
            )
            .execute(&mut *tx)
            .await, e => "Failed to insert server_metadata: {}", e);
        }

        let row = or_rollback!(tx, sqlx::query_as!(
            AdminServerRow,
            r#"
            SELECT s.server_id, s.server_name, s.server_fullname, s.server_ip, s.server_port,
                   s.community_id, s.online, s.readable_link, s.external_source_url,
                   sm.server_website, sm.server_discord_link, sm.server_source,
                   sm.timezone, sm.game, sm.source_by_id
            FROM server s
            LEFT JOIN server_metadata sm ON sm.server_id = s.server_id
            WHERE s.server_id = $1
            "#,
            server_id,
        )
        .fetch_one(&mut *tx)
        .await, e => "Failed to reload server: {}", e);

        or_ise!(tx.commit().await, e => "Failed to commit metadata update: {}", e);

        response!(ok row.into())
    }

    /// Permanently delete a server and its data. Requires the `superuser` role.
    ///
    /// Cascades to every row referencing this `server_id` (sessions, maps played, fetch status,
    /// etc.); this cannot be undone.
    #[oai(path = "/admin/servers-list/:server_id", method = "delete")]
    async fn delete_server_admin(
        &self,
        Data(data): Data<&AppData>,
        TokenBearer(user_token): TokenBearer,
        Path(server_id): Path<String>,
    ) -> Response<bool> {
        require!(check_superuser(data, user_token.id).await, "Unauthorized", ErrorCode::Forbidden);

        let result = or_ise!(sqlx::query!("DELETE FROM server WHERE server_id = $1", server_id)
            .execute(&*data.pool)
            .await, e => "Failed to delete server: {}", e);

        if result.rows_affected() == 0 {
            return response!(err "Server not found", ErrorCode::NotFound);
        }
        response!(ok true)
    }
}
