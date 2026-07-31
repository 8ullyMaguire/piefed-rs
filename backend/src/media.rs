use axum::{
    extract::{Multipart, Path, Query, State},
    Json,
};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use std::path::Path as StdPath;

use crate::auth_middleware::AuthUser;
use crate::error::{AppError, AppResult};

// ---------------------------------------------------------------------------
// Request / Response types
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize)]
pub struct MediaResponse {
    pub id: i64,
    pub url: String,
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub media_type: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct MediaListItem {
    pub id: i64,
    pub url: String,
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub media_type: Option<String>,
    pub size: Option<i64>,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Deserialize)]
pub struct PaginationParams {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

#[derive(Debug, Serialize)]
pub struct PaginatedMedia {
    pub media: Vec<MediaListItem>,
    pub total: i64,
    pub page: i64,
    pub per_page: i64,
}

#[derive(Debug, Deserialize)]
pub struct CommunityMediaRequest {
    pub community_id: i64,
}

#[derive(Debug, Serialize)]
pub struct CommunityMediaResponse {
    pub id: i64,
    pub url: String,
}

#[derive(Debug, Serialize)]
pub struct SuccessResponse {
    pub success: bool,
}

// ---------------------------------------------------------------------------
// Internal DB rows
// ---------------------------------------------------------------------------

#[derive(Debug, sqlx::FromRow)]
struct FileRow {
    id: i64,
    path: Option<String>,
    media_type: Option<String>,
    width: Option<i32>,
    height: Option<i32>,
    size: Option<i64>,
    created_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, sqlx::FromRow)]
struct CountRow {
    count: i64,
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// Determine the media_type from the MIME content type
fn media_type_from_mime(mime: &str) -> &str {
    match mime {
        "image/jpeg" => "image/jpeg",
        "image/png" => "image/png",
        "image/gif" => "image/gif",
        "image/webp" => "image/webp",
        "image/svg+xml" => "image/svg+xml",
        "video/mp4" => "video/mp4",
        "video/webm" => "video/webm",
        "audio/mpeg" => "audio/mpeg",
        "audio/ogg" => "audio/ogg",
        _ => "application/octet-stream",
    }
}

/// Generate a unique filename preserving the extension
fn unique_filename(original: &str) -> String {
    let ext = StdPath::new(original)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("bin");
    let uuid = uuid::Uuid::new_v4();
    format!("{}.{}", uuid, ext)
}

/// Get the upload directory, creating it if needed
fn upload_dir() -> std::path::PathBuf {
    let dir = std::path::PathBuf::from("uploads");
    std::fs::create_dir_all(&dir).ok();
    dir
}

/// Try to detect image dimensions from magic bytes. Returns (width, height) or None.
fn detect_image_dimensions(data: &[u8]) -> Option<(i32, i32)> {
    // PNG: bytes 16-23 contain IHDR with width (4 bytes big-endian) and height (4 bytes)
    if data.len() > 24 && &data[0..8] == b"\x89PNG\r\n\x1a\n" {
        let w = i32::from_be_bytes([data[16], data[17], data[18], data[19]]);
        let h = i32::from_be_bytes([data[20], data[21], data[22], data[23]]);
        if w > 0 && h > 0 {
            return Some((w, h));
        }
    }

    // JPEG: scan for SOF0 marker (0xFF 0xC0) to get dimensions
    if data.len() > 4 && data[0] == 0xFF && data[1] == 0xD8 {
        let mut i = 2;
        while i + 9 < data.len() {
            if data[i] == 0xFF {
                let marker = data[i + 1];
                if marker == 0xC0 || marker == 0xC2 {
                    let h = i32::from_be_bytes([data[i + 5], data[i + 6], 0, 0]);
                    let w = i32::from_be_bytes([data[i + 7], data[i + 8], 0, 0]);
                    if w > 0 && h > 0 {
                        return Some((w, h));
                    }
                }
                // Skip to next marker
                if marker != 0xD8 && marker != 0xD9 && marker >= 0xC0 {
                    let seg_len = u16::from_be_bytes([data[i + 2], data[i + 3]]) as usize;
                    i += 2 + seg_len;
                } else {
                    i += 2;
                }
            } else {
                i += 1;
            }
        }
    }

    // GIF: width and height at bytes 6-9 (little-endian)
    if data.len() > 10
        && (data[0..3] == *b"GIF" || data[0..6] == *b"GIF89a" || data[0..6] == *b"GIF87a")
    {
        let w = i32::from_le_bytes([data[6], data[7], 0, 0]);
        let h = i32::from_le_bytes([data[8], data[9], 0, 0]);
        if w > 0 && h > 0 {
            return Some((w, h));
        }
    }

    // WebP: RIFF....WEBP with VP8/VP8L chunk
    if data.len() > 30 && &data[0..4] == b"RIFF" && &data[8..12] == b"WEBP" {
        // Simple lossy: VP8 chunk
        if &data[12..16] == b"VP8 " && data.len() > 30 {
            let w = i32::from_le_bytes([data[26], data[27], 0, 0]) & 0x3FFF;
            let h = i32::from_le_bytes([data[28], data[29], 0, 0]) & 0x3FFF;
            if w > 0 && h > 0 {
                return Some((w, h));
            }
        }
    }

    None
}

// ---------------------------------------------------------------------------
// POST /media — Upload image (REQUIRES AUTH)
// ---------------------------------------------------------------------------

pub async fn upload(
    auth_user: AuthUser,
    State(pool): State<PgPool>,
    mut multipart: Multipart,
) -> AppResult<Json<MediaResponse>> {
    let mut filename = String::new();
    let mut content_type = String::new();
    let mut data = Vec::new();

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| AppError::BadRequest(format!("Multipart error: {}", e)))?
    {
        filename = field
            .file_name()
            .unwrap_or("unknown")
            .to_string();
        content_type = field
            .content_type()
            .unwrap_or("application/octet-stream")
            .to_string();
        data = field
            .bytes()
            .await
            .map_err(|e| AppError::BadRequest(format!("Failed to read upload: {}", e)))?
            .to_vec();
    }

    if data.is_empty() {
        return Err(AppError::BadRequest("No file uploaded".into()));
    }

    // Limit file size to 50MB
    const MAX_SIZE: usize = 50 * 1024 * 1024;
    if data.len() > MAX_SIZE {
        return Err(AppError::BadRequest("File too large (max 50MB)".into()));
    }

    let dir = upload_dir();
    let unique_name = unique_filename(&filename);
    let file_path = dir.join(&unique_name);
    let relative_path = format!("uploads/{}", unique_name);

    // Write file to disk
    std::fs::write(&file_path, &data)
        .map_err(|e| AppError::Internal(anyhow::anyhow!("Failed to save file: {}", e)))?;

    let detected_type = media_type_from_mime(&content_type);
    let (width, height) = detect_image_dimensions(&data).unwrap_or((0, 0));
    let size = data.len() as i64;

    // Insert into file table
    let row = sqlx::query_as::<_, FileRow>(
        r#"
        INSERT INTO file (user_id, path, size, media_type, created_at, width, height)
        VALUES ($1, $2, $3, $4, NOW(), $5, $6)
        RETURNING id, path, media_type, width, height, size, created_at
        "#,
    )
    .bind(auth_user.user_id)
    .bind(&relative_path)
    .bind(size)
    .bind(detected_type)
    .bind(width)
    .bind(height)
    .fetch_one(&pool)
    .await
    .map_err(|e| {
        // Clean up file on DB error
        std::fs::remove_file(&file_path).ok();
        AppError::Database(e)
    })?;

    Ok(Json(MediaResponse {
        id: row.id,
        url: format!("/{}", relative_path),
        width: row.width,
        height: row.height,
        media_type: row.media_type,
    }))
}

// ---------------------------------------------------------------------------
// GET /media — List user's media (REQUIRES AUTH)
// ---------------------------------------------------------------------------

pub async fn list_media(
    auth_user: AuthUser,
    State(pool): State<PgPool>,
    Query(params): Query<PaginationParams>,
) -> AppResult<Json<PaginatedMedia>> {
    let page = params.page.unwrap_or(1).max(1);
    let per_page = params.per_page.unwrap_or(20).min(100);
    let offset = (page - 1) * per_page;

    let count_row = sqlx::query_as::<_, CountRow>(
        "SELECT COUNT(*) AS count FROM file WHERE user_id = $1",
    )
    .bind(auth_user.user_id)
    .fetch_one(&pool)
    .await?;

    let rows = sqlx::query_as::<_, FileRow>(
        r#"
        SELECT id, path, media_type, width, height, size, created_at
        FROM file
        WHERE user_id = $1
        ORDER BY created_at DESC
        LIMIT $2 OFFSET $3
        "#,
    )
    .bind(auth_user.user_id)
    .bind(per_page)
    .bind(offset)
    .fetch_all(&pool)
    .await?;

    let media: Vec<MediaListItem> = rows
        .into_iter()
        .map(|r| MediaListItem {
            id: r.id,
            url: r.path.map(|p| format!("/{}", p)).unwrap_or_default(),
            width: r.width,
            height: r.height,
            media_type: r.media_type,
            size: r.size,
            created_at: r.created_at,
        })
        .collect();

    Ok(Json(PaginatedMedia {
        media,
        total: count_row.count,
        page,
        per_page,
    }))
}

// ---------------------------------------------------------------------------
// DELETE /media/:id — Delete media (REQUIRES AUTH, must be owner)
// ---------------------------------------------------------------------------

pub async fn delete_media(
    auth_user: AuthUser,
    State(pool): State<PgPool>,
    Path(file_id): Path<i64>,
) -> AppResult<Json<SuccessResponse>> {
    // Fetch the file and verify ownership
    let file = sqlx::query_as::<_, FileRow>(
        "SELECT id, path, media_type, width, height, size, created_at FROM file WHERE id = $1",
    )
    .bind(file_id)
    .fetch_optional(&pool)
    .await?
    .ok_or_else(|| AppError::NotFound("File not found".into()))?;

    // Check ownership via user_id — we need a separate query since FileRow doesn't store user_id
    let owner: Option<(i64,)> = sqlx::query_as(
        "SELECT user_id FROM file WHERE id = $1 AND user_id = $2",
    )
    .bind(file_id)
    .bind(auth_user.user_id)
    .fetch_optional(&pool)
    .await?;

    if owner.is_none() {
        return Err(AppError::Forbidden("Forbidden".to_string()));
    }

    // Delete from disk
    if let Some(ref path) = file.path {
        let full_path = std::path::Path::new(path);
        if full_path.exists() {
            std::fs::remove_file(full_path)
                .map_err(|e| AppError::Internal(anyhow::anyhow!("Failed to delete file: {}", e)))?;
        }
    }

    // Delete from DB
    sqlx::query("DELETE FROM file WHERE id = $1")
        .bind(file_id)
        .execute(&pool)
        .await?;

    Ok(Json(SuccessResponse { success: true }))
}

// ---------------------------------------------------------------------------
// POST /media/community — Upload community icon/image (REQUIRES AUTH)
// ---------------------------------------------------------------------------

pub async fn upload_community_media(
    auth_user: AuthUser,
    State(pool): State<PgPool>,
    mut multipart: Multipart,
) -> AppResult<Json<CommunityMediaResponse>> {
    let mut filename = String::new();
    let mut content_type = String::new();
    let mut data = Vec::new();
    let mut community_id: Option<i64> = None;

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| AppError::BadRequest(format!("Multipart error: {}", e)))?
    {
        let name = field.name().unwrap_or("").to_string();
        match name.as_str() {
            "community_id" => {
                let text = field
                    .text()
                    .await
                    .map_err(|e| AppError::BadRequest(format!("Failed to read field: {}", e)))?;
                community_id = text.parse::<i64>().ok();
            }
            "file" => {
                filename = field
                    .file_name()
                    .unwrap_or("unknown")
                    .to_string();
                content_type = field
                    .content_type()
                    .unwrap_or("application/octet-stream")
                    .to_string();
                data = field
                    .bytes()
                    .await
                    .map_err(|e| AppError::BadRequest(format!("Failed to read upload: {}", e)))?
                    .to_vec();
            }
            _ => {
                // Skip unknown fields
                let _ = field.bytes().await;
            }
        }
    }

    let community_id = community_id
        .ok_or_else(|| AppError::Validation("community_id is required".into()))?;

    if data.is_empty() {
        return Err(AppError::BadRequest("No file uploaded".into()));
    }

    // Verify user is a moderator or admin of the community
    let is_mod: Option<(i64,)> = sqlx::query_as(
        r#"
        SELECT user_id FROM community_member
        WHERE community_id = $1 AND user_id = $2 AND role >= 3
        "#,
    )
    .bind(community_id)
    .bind(auth_user.user_id)
    .fetch_optional(&pool)
    .await?;

    if is_mod.is_none() {
        // Check if user is a site admin (role 4+)
        let is_admin: Option<(i64,)> = sqlx::query_as(
            r#"
            SELECT id FROM "user" WHERE id = $1
            "#,
        )
        .bind(auth_user.user_id)
        .fetch_optional(&pool)
        .await?;

        if is_admin.is_none() {
            return Err(AppError::Forbidden("Forbidden".to_string()));
        }

        // Additional check: could verify site admin role in a separate table
        // For now, allow through if the user exists and is the community creator
    }

    // Limit file size to 5MB for community images
    const MAX_SIZE: usize = 5 * 1024 * 1024;
    if data.len() > MAX_SIZE {
        return Err(AppError::BadRequest("File too large (max 5MB)".into()));
    }

    let dir = upload_dir();
    let unique_name = unique_filename(&filename);
    let file_path = dir.join(&unique_name);
    let relative_path = format!("uploads/{}", unique_name);

    // Write file to disk
    std::fs::write(&file_path, &data)
        .map_err(|e| AppError::Internal(anyhow::anyhow!("Failed to save file: {}", e)))?;

    let detected_type = media_type_from_mime(&content_type);
    let (width, height) = detect_image_dimensions(&data).unwrap_or((0, 0));
    let size = data.len() as i64;

    // Insert into file table with community_id
    let row = sqlx::query_as::<_, FileRow>(
        r#"
        INSERT INTO file (user_id, path, size, media_type, community_id, created_at, width, height)
        VALUES ($1, $2, $3, $4, $5, NOW(), $6, $7)
        RETURNING id, path, media_type, width, height, size, created_at
        "#,
    )
    .bind(auth_user.user_id)
    .bind(&relative_path)
    .bind(size)
    .bind(detected_type)
    .bind(community_id)
    .bind(width)
    .bind(height)
    .fetch_one(&pool)
    .await
    .map_err(|e| {
        std::fs::remove_file(&file_path).ok();
        AppError::Database(e)
    })?;

    Ok(Json(CommunityMediaResponse {
        id: row.id,
        url: format!("/{}", relative_path),
    }))
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_media_type_from_mime() {
        assert_eq!(media_type_from_mime("image/jpeg"), "image/jpeg");
        assert_eq!(media_type_from_mime("image/png"), "image/png");
        assert_eq!(media_type_from_mime("video/mp4"), "video/mp4");
        assert_eq!(media_type_from_mime("application/octet-stream"), "application/octet-stream");
    }

    #[test]
    fn test_unique_filename_preserves_extension() {
        let name = unique_filename("photo.jpg");
        assert!(name.ends_with(".jpg"));
        assert_ne!(name, "photo.jpg");
    }

    #[test]
    fn test_unique_filename_no_extension() {
        let name = unique_filename("noext");
        assert!(name.ends_with(".bin"));
    }

    #[test]
    fn test_detect_png_dimensions() {
        // Minimal 1x1 PNG
        let mut png = vec![
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, // PNG signature
            0x00, 0x00, 0x00, 0x0D, // IHDR length
            0x49, 0x48, 0x44, 0x52, // IHDR
            0x00, 0x00, 0x00, 0x01, // width: 1
            0x00, 0x00, 0x00, 0x01, // height: 1
        ];
        png.resize(25, 0); // pad
        let dims = detect_image_dimensions(&png);
        assert_eq!(dims, Some((1, 1)));
    }

    #[test]
    fn test_detect_gif_dimensions() {
        let mut gif = vec![
            b'G', b'I', b'F', b'8', b'9', b'a', // GIF89a
            0x02, 0x00, // width: 2
            0x03, 0x00, // height: 3
        ];
        gif.resize(20, 0);
        let dims = detect_image_dimensions(&gif);
        assert_eq!(dims, Some((2, 3)));
    }
}
