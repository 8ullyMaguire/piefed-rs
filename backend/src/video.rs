use axum::extract::{Multipart, State};
use axum::Json;
use serde::Serialize;
use sqlx::PgPool;

use crate::auth_middleware::AuthUser;
use crate::error::{AppError, AppResult};

// ---------------------------------------------------------------------------
// Response type
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize)]
pub struct VideoUploadResponse {
    pub id: i64,
    pub url: String,
    pub media_type: String,
}

// ---------------------------------------------------------------------------
// Allowed video MIME types
// ---------------------------------------------------------------------------

const ALLOWED_VIDEO_TYPES: &[&str] = &[
    "video/mp4",
    "video/webm",
    "video/ogg",
    "video/quicktime",
    "video/x-msvideo",
    "video/x-matroska",
];

/// Max upload size: 500 MiB
const MAX_UPLOAD_BYTES: usize = 500 * 1024 * 1024;

// ---------------------------------------------------------------------------
// POST /api/video — Upload a video (REQUIRES AUTH)
// ---------------------------------------------------------------------------

pub async fn upload(
    State(pool): State<PgPool>,
    auth: AuthUser,
    mut multipart: Multipart,
) -> AppResult<Json<VideoUploadResponse>> {
    let mut filename = String::new();
    let mut content_type = String::new();
    let mut data: Vec<u8> = Vec::new();

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| AppError::BadRequest(format!("Failed to read multipart field: {}", e)))?
    {
        filename = field.file_name().unwrap_or("unknown").to_string();
        content_type = field
            .content_type()
            .unwrap_or("application/octet-stream")
            .to_string();

        data = field
            .bytes()
            .await
            .map_err(|e| AppError::BadRequest(format!("Failed to read file bytes: {}", e)))?
            .to_vec();
    }

    if data.is_empty() {
        return Err(AppError::Validation("No video file uploaded".into()));
    }

    if data.len() > MAX_UPLOAD_BYTES {
        return Err(AppError::Validation(format!(
            "File too large: {} bytes (max {} bytes)",
            data.len(),
            MAX_UPLOAD_BYTES
        )));
    }

    if !ALLOWED_VIDEO_TYPES.contains(&content_type.as_str()) {
        return Err(AppError::Validation(format!(
            "Unsupported video type '{}'. Allowed: {}",
            content_type,
            ALLOWED_VIDEO_TYPES.join(", ")
        )));
    }

    // Ensure upload directory exists
    let upload_dir = std::env::var("UPLOAD_DIR").unwrap_or_else(|_| "uploads".to_string());
    let video_dir = std::path::PathBuf::from(&upload_dir).join("videos");
    std::fs::create_dir_all(&video_dir).map_err(|e| {
        AppError::Internal(anyhow::anyhow!("Failed to create upload dir: {}", e))
    })?;

    // Generate a unique filename to avoid collisions
    let unique_name = uuid::Uuid::new_v4().to_string();
    let ext = std::path::Path::new(&filename)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("mp4");
    let stored_filename = format!("{}.{}", unique_name, ext);
    let file_path = video_dir.join(&stored_filename);

    // Write file to disk
    std::fs::write(&file_path, &data).map_err(|e| {
        AppError::Internal(anyhow::anyhow!("Failed to write video file: {}", e))
    })?;

    // Build the public URL
    let base_url = std::env::var("DOMAIN").unwrap_or_else(|_| "localhost".to_string());
    let url = format!("https://{}/uploads/videos/{}", base_url, stored_filename);
    let size = data.len() as i64;

    // Insert into the `file` table with media_type = 'video'
    let row = sqlx::query_scalar::<_, i64>(
        r#"
        INSERT INTO file (user_id, path, size, media_type, created_at)
        VALUES ($1, $2, $3, 'video', NOW())
        RETURNING id
        "#,
    )
    .bind(auth.user_id)
    .bind(&url)
    .bind(size)
    .fetch_one(&pool)
    .await?;

    Ok(Json(VideoUploadResponse {
        id: row,
        url,
        media_type: "video".to_string(),
    }))
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_allowed_video_types_contain_common() {
        assert!(ALLOWED_VIDEO_TYPES.contains(&"video/mp4"));
        assert!(ALLOWED_VIDEO_TYPES.contains(&"video/webm"));
    }

    #[test]
    fn test_max_upload_bytes_is_500mb() {
        assert_eq!(MAX_UPLOAD_BYTES, 500 * 1024 * 1024);
    }

    #[test]
    fn test_video_upload_response_serialize() {
        let resp = VideoUploadResponse {
            id: 42,
            url: "https://example.com/uploads/videos/abc.mp4".to_string(),
            media_type: "video".to_string(),
        };
        let json = serde_json::to_string(&resp).unwrap();
        assert!(json.contains("\"id\":42"));
        assert!(json.contains("\"media_type\":\"video\""));
    }
}
