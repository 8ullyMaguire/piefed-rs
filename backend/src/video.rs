use axum::{extract::{State, Multipart}, Json};
use serde::Serialize;
use sqlx::PgPool;
use chrono::{DateTime, Utc};

#[derive(Debug, Serialize)]
pub struct VideoResponse {
    pub id: String,
    pub url: String,
    pub filename: String,
    pub thumbnail_url: Option<String>,
    pub duration_secs: Option<i32>,
    pub size: i64,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, sqlx::FromRow)]
struct VideoRow {
    id: String,
    url: String,
    filename: String,
    thumbnail_url: Option<String>,
    duration_secs: Option<i32>,
    size: i64,
    created_at: DateTime<Utc>,
}

pub async fn upload(
    State(pool): State<PgPool>,
    mut multipart: Multipart,
) -> Result<Json<VideoResponse>, (axum::http::StatusCode, String)> {
    let mut filename = String::new();
    let mut data = Vec::new();

    while let Some(field) = multipart.next_field().await
        .map_err(|e| (axum::http::StatusCode::BAD_REQUEST, e.to_string()))?
    {
        filename = field.file_name().unwrap_or("unknown").to_string();
        data = field.bytes().await
            .map_err(|e| (axum::http::StatusCode::BAD_REQUEST, e.to_string()))?
            .to_vec();
    }

    if data.is_empty() {
        return Err((axum::http::StatusCode::BAD_REQUEST, "No file uploaded".to_string()));
    }

    // In production: transcode, generate thumbnail, upload to S3
    let url = format!("/uploads/videos/{}", filename);
    let thumbnail_url = Some(format!("/uploads/videos/thumbs/{}.jpg", filename.trim_end_matches(".mp4")));
    let size = data.len() as i64;

    let video = sqlx::query_as::<_, VideoRow>(
        r#"
        INSERT INTO videos (url, filename, thumbnail_url, size)
        VALUES ($1, $2, $3, $4)
        RETURNING id, url, filename, thumbnail_url, duration_secs, size, created_at
        "#
    )
    .bind(&url)
    .bind(&filename)
    .bind(&thumbnail_url)
    .bind(size)
    .fetch_one(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(VideoResponse {
        id: video.id,
        url: video.url,
        filename: video.filename,
        thumbnail_url: video.thumbnail_url,
        duration_secs: video.duration_secs,
        size: video.size,
        created_at: video.created_at,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_video_response_serialize() {
        let resp = VideoResponse {
            id: "1".to_string(),
            url: "/uploads/videos/test.mp4".to_string(),
            filename: "test.mp4".to_string(),
            thumbnail_url: Some("/uploads/videos/thumbs/test.jpg".to_string()),
            duration_secs: Some(120),
            size: 1024000,
            created_at: Utc::now(),
        };
        let json = serde_json::to_string(&resp).unwrap();
        assert!(json.contains("test.mp4"));
    }
}
