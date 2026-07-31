use std::env;
use std::path::PathBuf;

/// Application configuration loaded from environment variables.
#[derive(Clone, Debug)]
pub struct Config {
    /// PostgreSQL connection URL
    pub database_url: String,
    /// Redis connection URL (for caching, sessions, pub/sub)
    pub redis_url: String,
    /// JWT signing secret
    pub jwt_secret: String,
    /// Public domain name (e.g. "piefed.example.com")
    pub domain: String,
    /// Server listen port
    pub port: u16,
    /// Directory for uploaded files
    pub upload_dir: PathBuf,
}

impl Config {
    /// Load configuration from environment variables, falling back to
    /// development defaults where appropriate.
    pub fn from_env() -> Self {
        let database_url = env::var("DATABASE_URL")
            .unwrap_or_else(|_| "postgres://localhost/pyfedi".to_string());

        let redis_url = env::var("REDIS_URL")
            .unwrap_or_else(|_| "redis://127.0.0.1:6379".to_string());

        let jwt_secret = env::var("JWT_SECRET")
            .unwrap_or_else(|_| "dev-secret-change-me-in-production".to_string());

        let domain = env::var("DOMAIN")
            .unwrap_or_else(|_| "localhost".to_string());

        let port: u16 = env::var("PORT")
            .unwrap_or_else(|_| "8006".to_string())
            .parse()
            .expect("PORT must be a valid u16");

        let upload_dir = env::var("UPLOAD_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("uploads"));

        Self {
            database_url,
            redis_url,
            jwt_secret,
            domain,
            port,
            upload_dir,
        }
    }

    /// Build the base URL for this instance (e.g. "https://piefed.example.com").
    pub fn base_url(&self) -> String {
        if self.port == 80 || self.port == 443 {
            format!("https://{}", self.domain)
        } else {
            format!("https://{}:{}", self.domain, self.port)
        }
    }

    /// Absolute path to the videos sub-directory inside upload_dir.
    pub fn video_dir(&self) -> PathBuf {
        self.upload_dir.join("videos")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_config_from_env_defaults() {
        // Clear any overriding env vars so defaults kick in.
        // (In a real test suite you'd isolate env per test.)
        let cfg = Config::from_env();
        assert!(!cfg.database_url.is_empty());
        assert!(!cfg.redis_url.is_empty());
        assert!(cfg.port > 0);
        assert!(cfg.jwt_secret.len() > 0);
    }

    #[test]
    fn test_base_url_without_standard_port() {
        let cfg = Config {
            database_url: String::new(),
            redis_url: String::new(),
            jwt_secret: String::new(),
            domain: "example.com".to_string(),
            port: 8006,
            upload_dir: PathBuf::from("/tmp"),
        };
        assert_eq!(cfg.base_url(), "https://example.com:8006");
    }

    #[test]
    fn test_base_url_with_standard_port() {
        let cfg = Config {
            database_url: String::new(),
            redis_url: String::new(),
            jwt_secret: String::new(),
            domain: "example.com".to_string(),
            port: 80,
            upload_dir: PathBuf::from("/tmp"),
        };
        assert_eq!(cfg.base_url(), "https://example.com");
    }

    #[test]
    fn test_video_dir() {
        let cfg = Config {
            database_url: String::new(),
            redis_url: String::new(),
            jwt_secret: String::new(),
            domain: String::new(),
            port: 0,
            upload_dir: PathBuf::from("/data/uploads"),
        };
        assert_eq!(cfg.video_dir(), PathBuf::from("/data/uploads/videos"));
    }
}
