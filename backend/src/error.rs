use axum::{http::StatusCode, response::IntoResponse, Json};
use serde_json::json;

#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("Authentication required")]
    Unauthorized,

    #[error("Invalid or expired token")]
    InvalidToken,

    #[error("Forbidden: {0}")]
    Forbidden(String),

    #[error("Not found: {0}")]
    NotFound(String),

    #[error("Conflict: {0}")]
    Conflict(String),

    #[error("Validation error: {0}")]
    Validation(String),

    #[error("Bad request: {0}")]
    BadRequest(String),

    /// pyfedi alpha API exception envelope: HTTP `<code>`, body
    /// `{"code": <code>, "message": <message>, "status": <status>}` — what
    /// `shared_error_handler` returns for a raised Exception / ApiAuthError.
    #[error("API error {code}: {message}")]
    Api { code: u16, message: String, status: String },

    #[error("Internal server error")]
    Internal(#[from] anyhow::Error),

    #[error("Database error")]
    Database(#[from] sqlx::Error),
}

impl AppError {
    /// pyfedi alpha `raise Exception(msg)` -> `{"code":400,"message":msg,"status":"Bad Request"}`.
    pub fn api_bad_request(message: impl Into<String>) -> Self {
        AppError::Api {
            code: 400,
            message: message.into(),
            status: "Bad Request".to_string(),
        }
    }

    /// pyfedi alpha `ApiAuthError(msg)` -> 401 `{"message":msg,"status":"Unauthorized"}`.
    pub fn api_auth(message: impl Into<String>) -> Self {
        AppError::Api {
            code: 401,
            message: message.into(),
            status: "Unauthorized".to_string(),
        }
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> axum::response::Response {
        if let AppError::Api {
            code,
            message,
            status,
        } = &self
        {
            let http = StatusCode::from_u16(*code).unwrap_or(StatusCode::BAD_REQUEST);
            return (
                http,
                Json(json!({ "code": code, "message": message, "status": status })),
            )
                .into_response();
        }
        let (status, message) = match &self {
            AppError::Unauthorized => (StatusCode::UNAUTHORIZED, self.to_string()),
            AppError::InvalidToken => (StatusCode::UNAUTHORIZED, self.to_string()),
            AppError::Forbidden(_) => (StatusCode::FORBIDDEN, self.to_string()),
            AppError::NotFound(_) => (StatusCode::NOT_FOUND, self.to_string()),
            AppError::Conflict(_) => (StatusCode::CONFLICT, self.to_string()),
            AppError::Validation(_) => (StatusCode::UNPROCESSABLE_ENTITY, self.to_string()),
            AppError::BadRequest(_) => (StatusCode::BAD_REQUEST, self.to_string()),
            AppError::Api { code, message, .. } => (
                StatusCode::from_u16(*code).unwrap_or(StatusCode::BAD_REQUEST),
                message.clone(),
            ),
            AppError::Internal(e) => {
                tracing::error!("Internal error: {:?}", e);
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Internal server error".to_string(),
                )
            }
            AppError::Database(e) => {
                tracing::error!("Database error: {:?}", e);
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Database error".to_string(),
                )
            }
        };

        (status, Json(json!({ "error": message }))).into_response()
    }
}

pub type AppResult<T> = Result<T, AppError>;
