use std::env;
use std::path::PathBuf;

use anyhow::{Context, Result};

/// The base every ActivityPub id this instance emits is built from —
/// `{base}/u/{name}`, `{base}/c/{name}`, `{base}/f/{name}`, `{base}/site` — so
/// this is the single place federation URLs come from.
///
/// There used to be three copies of it (`alpha_site_comm`, `alpha_user_reply`,
/// `alpha_post_pm`). Two of them bypassed `Config`: one read `DOMAIN` and built
/// `https://{domain}`, the other read **`AP_DOMAIN`**, which nothing in the repo
/// or on the host has ever set — so on the deployment, which sets `DOMAIN` and
/// `PUBLIC_URL`, every alpha reply's `actor_id` was built from
/// `https://localhost`: an id resolving to nobody, emitted inside the
/// instance's own API responses. The third copy had the right implementation
/// and no callers.
///
/// `Config::base_url` returns `PUBLIC_URL` when it is set, which is what a
/// proxied instance needs (the deployment is behind Cloudflare on a port
/// nginx owns, so `https://{domain}:{port}` is wrong there).
pub fn ap_base() -> String {
    Config::from_env()
        .map(|c| c.base_url())
        .unwrap_or_else(|_| "http://localhost:8006".to_string())
}

/// The host part of an ActivityPub id, port included when one is published.
///
/// Pure on purpose. The old `ap_domain()` read the environment, so its test
/// passed on a developer machine and failed on the deployment host — a test
/// that cannot answer whether the code is right.
pub fn ap_domain_of(base_url: &str) -> String {
    base_url
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(base_url)
        .trim_end_matches('/')
        .to_string()
}

/// The domain this instance publishes, as the alpha views report it.
pub fn ap_domain() -> String {
    ap_domain_of(&ap_base())
}

/// The domain this instance is **stored** under: `instance.domain` for the local
/// row, and the value every `WHERE domain = $1` lookup is matched against.
///
/// Not the same question as `ap_domain()`, and keeping them apart is the point.
/// The published base carries a port when the instance is not proxied
/// (`http://localhost:8099`), while rows are keyed by the bare `DOMAIN`
/// (`localhost`); a lookup bound to the published form silently matches nothing
/// and the caller reads the resulting empty string as "no warning configured".
/// That is exactly how the alpha view lost the site's posting warning.
pub fn stored_domain() -> String {
    Config::from_env()
        .map(|c| c.domain)
        .unwrap_or_else(|_| "localhost".to_string())
}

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
    /// Explicit public URL, for an instance served behind a proxy on a
    /// different port than it listens on (e.g. "https://piefed.example.com").
    /// `None` when unset, in which case the URL is derived from DOMAIN/PORT.
    pub public_url: Option<String>,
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
        // An empty DOMAIN is an unset DOMAIN, the same rule REDIS_URL follows:
        // `DOMAIN=` in an env file is a placeholder someone forgot to fill in,
        // and honouring it literally publishes ids like `https://:8006/u/alice`.
        let domain = env::var("DOMAIN")
            .ok()
            .filter(|d| !d.trim().is_empty())
            .unwrap_or_else(|| "localhost".to_string());

        let port: u16 = env::var("PORT")
            .unwrap_or_else(|_| "8006".to_string())
            .parse()
            .context("PORT must be a valid u16")?;

        // A proxied instance listens on one port and is reached on another, so
        // the port it happens to bind must not decide the URLs it publishes.
        // Trailing slashes are stripped so callers can write either form.
        let public_url = env::var("PUBLIC_URL")
            .ok()
            .map(|v| v.trim().trim_end_matches('/').to_string())
            .filter(|v| !v.is_empty());

        let upload_dir = env::var("UPLOAD_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("uploads"));

        Ok(Self {
            database_url,
            redis_url,
            jwt_secret,
            domain,
            port,
            public_url,
            upload_dir,
        })
    }

    /// Build the base URL for this instance (e.g. "https://piefed.example.com").
    ///
    /// `PUBLIC_URL` wins when it is set. Otherwise the URL is derived from
    /// `DOMAIN` and `PORT`, which is only correct when the port the process
    /// listens on is also the port the world reaches it on — behind nginx it is
    /// not, and the derived form would publish `https://host:8021/...`.
    pub fn base_url(&self) -> String {
        if let Some(public_url) = &self.public_url {
            return public_url.clone();
        }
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

    /// The base every emitted ActivityPub id is built from. Two of the three
    /// copies this replaced read the environment directly — one of them
    /// `AP_DOMAIN`, which nothing sets — so on the deployment (which sets
    /// `DOMAIN` and `PUBLIC_URL`) every alpha reply id pointed at localhost.
    #[test]
    fn test_ap_base_honours_public_url() {
        let _lock = ENV_LOCK.lock().unwrap();
        let _guard = EnvGuard::set(&[
            ("DATABASE_URL", "postgres://localhost/test"),
            ("JWT_SECRET", "test-secret"),
            ("DOMAIN", "internal.example"),
            ("PORT", "8021"),
            ("PUBLIC_URL", "https://piefed.example"),
        ]);

        // A proxied instance publishes PUBLIC_URL as-is: `https://{domain}:{port}`
        // is wrong behind a proxy, which is the deployment's situation.
        assert_eq!(ap_base(), "https://piefed.example");
        assert_eq!(ap_domain(), "piefed.example");
    }

    #[test]
    fn test_ap_base_without_public_url_uses_domain_and_port() {
        let _lock = ENV_LOCK.lock().unwrap();
        env::remove_var("PUBLIC_URL");
        let _guard = EnvGuard::set(&[
            ("DATABASE_URL", "postgres://localhost/test"),
            ("JWT_SECRET", "test-secret"),
            ("DOMAIN", "example.com"),
            ("PORT", "9000"),
        ]);

        assert_eq!(ap_base(), "https://example.com:9000");
        assert_eq!(ap_domain(), "example.com:9000");
    }

    /// The stored identity and the published base answer different questions, and
    /// the port is what separates them: a row is keyed `localhost`, the published
    /// base is `http://localhost:8099`. Binding a lookup to the published form
    /// matches nothing and the empty result reads as "nothing configured" — which
    /// is how the alpha community view lost the site's posting warning.
    #[test]
    fn test_stored_domain_has_no_published_port() {
        let _lock = ENV_LOCK.lock().unwrap();
        env::remove_var("PUBLIC_URL");
        let _guard = EnvGuard::set(&[
            ("DATABASE_URL", "postgres://localhost/test"),
            ("JWT_SECRET", "test-secret"),
            ("DOMAIN", "example.com"),
            ("PORT", "8099"),
        ]);

        assert_eq!(stored_domain(), "example.com");
        assert_eq!(ap_domain(), "example.com:8099");
        assert_ne!(
            stored_domain(),
            ap_domain(),
            "a lookup key must not carry a port the rows do not have"
        );
    }

    /// Pure, so the assertions are about the rule rather than about whichever
    /// environment the test happens to run in.
    #[test]
    fn test_ap_domain_of_is_pure() {
        assert_eq!(ap_domain_of("https://piefed.example"), "piefed.example");
        assert_eq!(
            ap_domain_of("https://piefed.example:8443"),
            "piefed.example:8443",
            "a published port is part of the host"
        );
        assert_eq!(ap_domain_of("http://localhost:8006"), "localhost:8006");
        assert_eq!(
            ap_domain_of("https://piefed.example/"),
            "piefed.example",
            "a trailing slash is not part of the host"
        );
        assert_eq!(
            ap_domain_of("piefed.example"),
            "piefed.example",
            "a base without a scheme still yields its host"
        );
    }

    #[test]
    fn test_config_empty_domain_is_localhost() {
        let _lock = ENV_LOCK.lock().unwrap();
        let _guard = EnvGuard::set(&[
            ("DATABASE_URL", "postgres://localhost/test"),
            ("JWT_SECRET", "test-secret"),
            ("PORT", "8006"),
            // `DOMAIN=` in an env file is a placeholder nobody filled in; honouring
            // it literally publishes ids like `https://:8006/u/alice`.
            ("DOMAIN", ""),
        ]);

        let cfg = Config::from_env().unwrap();
        assert_eq!(cfg.domain, "localhost");
        assert_eq!(cfg.base_url(), "https://localhost:8006");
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
            public_url: None,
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
            public_url: None,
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
            public_url: None,
            upload_dir: PathBuf::from("/data/uploads"),
        };
        assert_eq!(cfg.video_dir(), PathBuf::from("/data/uploads/videos"));
    }

    /// The deployment case: the app listens on 8021 and nginx serves 8020, so
    /// the derived URL would be wrong twice over (wrong port, and a port at all).
    #[test]
    fn test_public_url_wins_over_the_derived_one() {
        let cfg = Config {
            database_url: String::new(),
            redis_url: None,
            jwt_secret: String::new(),
            domain: "piefed.polarisocial.xyz".to_string(),
            port: 8021,
            public_url: Some("https://piefed.polarisocial.xyz".to_string()),
            upload_dir: PathBuf::from("/tmp"),
        };
        assert_eq!(cfg.base_url(), "https://piefed.polarisocial.xyz");
        assert!(
            !cfg.base_url().contains("8021"),
            "the port the process binds must never appear in a URL it publishes"
        );
    }

    #[test]
    fn test_public_url_is_read_from_the_environment_and_normalised() {
        let _lock = ENV_LOCK.lock().unwrap();
        // Two guards, two names: shadowing one with the other would drop the
        // first here, restoring DATABASE_URL/JWT_SECRET mid-test and making the
        // second `from_env()` fail for a reason that has nothing to do with
        // PUBLIC_URL.
        let _guard = EnvGuard::set(&[
            ("DATABASE_URL", "postgres://localhost/test"),
            ("JWT_SECRET", "a-real-secret"),
            ("PUBLIC_URL", "  https://piefed.polarisocial.xyz/  "),
        ]);
        assert_eq!(
            Config::from_env().unwrap().base_url(),
            "https://piefed.polarisocial.xyz",
            "surrounding whitespace and a trailing slash must not survive into \
             every published URL"
        );

        let _guard_cleared = EnvGuard::set(&[("PUBLIC_URL", "")]);
        assert!(
            Config::from_env().unwrap().public_url.is_none(),
            "an empty PUBLIC_URL means unset, not a base URL of \"\""
        );
    }
}
