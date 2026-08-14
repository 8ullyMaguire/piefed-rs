use std::env;
use std::path::PathBuf;

use anyhow::{Context, Result};

/// Application configuration loaded from environment variables.
///
/// All values are read once at startup. The server panics (via `?` in
/// `from_env`) if a required variable is missing, which is the correct
/// behaviour — fail fast rather than serve with broken config.
#[derive(Clone, Debug)]
pub struct Config {
    /// PostgreSQL connection URL
    pub database_url: String,
    /// Redis connection URL — `None` when REDIS_URL is unset or empty
    pub redis_url: Option<String>,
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
    /// Load configuration from environment variables.
    ///
    /// Required variables (server refuses to start without them):
    /// - `DATABASE_URL`
    /// - `JWT_SECRET`
    ///
    /// Optional / defaulted variables:
    /// - `REDIS_URL`        → `None` if unset or empty
    /// - `DOMAIN`           → `"localhost"`
    /// - `PORT`             → `8006`
    /// - `UPLOAD_DIR`       → `"uploads"`
    pub fn from_env() -> Result<Self> {
        let database_url =
            env::var("DATABASE_URL").context("DATABASE_URL environment variable is required")?;
        let jwt_secret =
            env::var("JWT_SECRET").context("JWT_SECRET environment variable is required")?;
        if jwt_secret == "change-me-in-production" {
            anyhow::bail!(
                "JWT_SECRET is still the default placeholder. \
                 Set a real secret before starting the server."
            );
        }

        let redis_url = env::var("REDIS_URL").ok().filter(|v| !v.is_empty());
        let domain = env::var("DOMAIN").unwrap_or_else(|_| "localhost".to_string());

        let port: u16 = env::var("PORT")
            .unwrap_or_else(|_| "8006".to_string())
            .parse()
            .context("PORT must be a valid u16")?;

        let upload_dir = env::var("UPLOAD_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("uploads"));

        Ok(Self {
            database_url,
            redis_url,
            jwt_secret,
            domain,
            port,
            upload_dir,
        })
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
    use std::env;
    use std::sync::Mutex;

    /// Serializes env-var mutations across tests (env is process-global).
    static ENV_LOCK: Mutex<()> = Mutex::new(());

    /// Helper to set env vars for tests and clean up afterwards.
    struct EnvGuard(Vec<String>);

    impl EnvGuard {
        fn set(vars: &[(&str, &str)]) -> Self {
            for &(k, v) in vars {
                env::set_var(k, v);
            }
            Self(vars.iter().map(|(k, _)| k.to_string()).collect())
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            for k in &self.0 {
                env::remove_var(k);
            }
        }
    }

    #[test]
    fn test_config_from_env_all_set() {
        let _lock = ENV_LOCK.lock().unwrap();
        let _guard = EnvGuard::set(&[
            ("DATABASE_URL", "postgres://user:pass@host/db"),
            ("JWT_SECRET", "super-secret-key"),
            ("PORT", "9000"),
            ("DOMAIN", "example.com"),
            ("REDIS_URL", "redis://127.0.0.1:6379"),
            ("UPLOAD_DIR", "/data/uploads"),
        ]);

        let cfg = Config::from_env().unwrap();
        assert_eq!(cfg.database_url, "postgres://user:pass@host/db");
        assert_eq!(cfg.jwt_secret, "super-secret-key");
        assert_eq!(cfg.port, 9000);
        assert_eq!(cfg.domain, "example.com");
        assert_eq!(cfg.redis_url.as_deref(), Some("redis://127.0.0.1:6379"));
        assert_eq!(cfg.upload_dir, PathBuf::from("/data/uploads"));
    }

    #[test]
    fn test_config_redis_optional() {
        let _lock = ENV_LOCK.lock().unwrap();
        let _guard = EnvGuard::set(&[
            ("DATABASE_URL", "postgres://localhost/test"),
            ("JWT_SECRET", "test-secret"),
        ]);
        env::remove_var("REDIS_URL");

        let cfg = Config::from_env().unwrap();
        assert!(cfg.redis_url.is_none());
    }

    #[test]
    fn test_config_empty_redis_is_none() {
        let _lock = ENV_LOCK.lock().unwrap();
        let _guard = EnvGuard::set(&[
            ("DATABASE_URL", "postgres://localhost/test"),
            ("JWT_SECRET", "test-secret"),
            ("REDIS_URL", ""),
        ]);

        let cfg = Config::from_env().unwrap();
        assert!(cfg.redis_url.is_none());
    }

    #[test]
    fn test_config_defaults() {
        let _lock = ENV_LOCK.lock().unwrap();
        let _guard = EnvGuard::set(&[
            ("DATABASE_URL", "postgres://localhost/test"),
            ("JWT_SECRET", "test-secret"),
        ]);
        env::remove_var("PORT");
        env::remove_var("DOMAIN");
        env::remove_var("UPLOAD_DIR");

        let cfg = Config::from_env().unwrap();
        assert_eq!(cfg.port, 8006);
        assert_eq!(cfg.domain, "localhost");
        assert_eq!(cfg.upload_dir, PathBuf::from("uploads"));
    }

    #[test]
    fn test_config_missing_database_url_fails() {
        let _lock = ENV_LOCK.lock().unwrap();
        let _guard = EnvGuard::set(&[("JWT_SECRET", "test-secret")]);
        env::remove_var("DATABASE_URL");

        assert!(Config::from_env().is_err());
    }

    #[test]
    fn test_config_missing_jwt_secret_fails() {
        let _lock = ENV_LOCK.lock().unwrap();
        let _guard = EnvGuard::set(&[("DATABASE_URL", "postgres://localhost/test")]);
        env::remove_var("JWT_SECRET");

        assert!(Config::from_env().is_err());
    }

    #[test]
    fn test_config_rejects_default_jwt_secret() {
        let _lock = ENV_LOCK.lock().unwrap();
        let _guard = EnvGuard::set(&[
            ("DATABASE_URL", "postgres://localhost/test"),
            ("JWT_SECRET", "change-me-in-production"),
        ]);

        let err = Config::from_env().unwrap_err();
        assert!(err.to_string().contains("JWT_SECRET"));
    }

    #[test]
    fn test_base_url_without_standard_port() {
        let cfg = Config {
            database_url: String::new(),
            redis_url: None,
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
            redis_url: None,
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
            redis_url: None,
            jwt_secret: String::new(),
            domain: String::new(),
            port: 0,
            upload_dir: PathBuf::from("/data/uploads"),
        };
        assert_eq!(cfg.video_dir(), PathBuf::from("/data/uploads/videos"));
    }
}
