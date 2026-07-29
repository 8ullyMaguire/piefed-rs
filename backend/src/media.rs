use axum::{extract::{State, Multipart}, Json};
use serde::Serialize;
use sqlx::PgPool;
use chrono::{DateTime, Utc};

#[derive(Debug, Serialize)]
pub struct MediaResponse {
    pub id: String,
    pub url: String,
    pub filename: String,
    pub content_type: String,
    pub size: i64,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, sqlx::FromRow)]
struct MediaRow {
    id: String,
    url: String,
    filename: String,
    content_type: String,
    size: i64,
    created_at: DateTime<Utc>,
}

pub async fn upload(
    State(pool): State<PgPool>,
    mut multipart: Multipart,
) -> Result<Json<MediaResponse>, (axum::http::StatusCode, String)> {
    let mut filename = String::new();
    let mut content_type = String::new();
    let mut data = Vec::new();

    while let Some(field) = multipart.next_field().await
        .map_err(|e| (axum::http::StatusCode::BAD_REQUEST, e.to_string()))? 
    {
        filename = field.file_name()
            .unwrap_or("unknown")
            .to_string();
        content_type = field.content_type()
            .unwrap_or("application/octet-stream")
            .to_string();
        
        data = field.bytes().await
            .map_err(|e| (axum::http::StatusCode::BAD_REQUEST, e.to_string()))?
            .to_vec();
    }

    if data.is_empty() {
        return Err((axum::http::StatusCode::BAD_REQUEST, "No file uploaded".to_string()));
    }

    // In production, upload to S3 or similar
    let url = format!("/uploads/{}", filename);
    let size = data.len() as i64;

    let media = sqlx::query_as::<_, MediaRow>(
        r#"
        INSERT INTO media (url, filename, content_type, size)
        VALUES ($1, $2, $3, $4)
        RETURNING id, url, filename, content_type, size, created_at
        "#
    )
    .bind(&url)
    .bind(&filename)
    .bind(&content_type)
    .bind(size)
    .fetch_one(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(MediaResponse {
        id: media.id,
        url: media.url,
        filename: media.filename,
        content_type: media.content_type,
        size: media.size,
        created_at: media.created_at,
    }))
}

pub async fn list(
    State(pool): State<PgPool>,
) -> Result<Json<Vec<MediaResponse>>, (axum::http::StatusCode, String)> {
    let media = sqlx::query_as::<_, MediaRow>(
        r#"
        SELECT id, url, filename, content_type, size, created_at
        FROM media
        ORDER BY created_at DESC
        LIMIT 50
        "#
    )
    .fetch_all(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(media.into_iter().map(|m| MediaResponse {
        id: m.id,
        url: m.url,
        filename: m.filename,
        content_type: m.content_type,
        size: m.size,
        created_at: m.created_at,
    }).collect()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_media_response_serialize() {
        let resp = MediaResponse {
            id: "1".to_string(),
            url: "/uploads/test.jpg".to_string(),
            filename: "test.jpg".to_string(),
            content_type: "image/jpeg".to_string(),
            size: 1024,
            created_at: Utc::now(),
        };
        let json = serde_json::to_string(&resp).unwrap();
        assert!(json.contains(r#""filename":"test.jpg""#));
    }
}
