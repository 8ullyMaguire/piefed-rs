//! Email delivery (pyfedi `send_verification_email`, app/email.py).
//!
//! Upstream reads `MAIL_SERVER`, `MAIL_PORT`, `MAIL_USE_TLS`,
//! `MAIL_USERNAME`/`MAIL_PASSWORD`, `MAIL_FROM` from app config. The port reads
//! the same names from the environment. With `MAIL_SERVER` unset the send is
//! a no-op, matching upstream's unconfigured mailer; registration still sets
//! the verification token (and the dev-only token response remains available).

use std::env;
use std::time::Duration;

use lettre::message::{Mailbox, MultiPart};
use lettre::transport::smtp::authentication::Credentials;
use lettre::transport::smtp::AsyncSmtpTransport;
use lettre::{AsyncTransport, Message, Tokio1Executor};
use sqlx::PgPool;

use crate::error::AppResult;

fn env_bool(name: &str, default: bool) -> bool {
    match env::var(name) {
        Ok(v) => matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"),
        Err(_) => default,
    }
}

/// Render the exact upstream verification.txt / verification.html templates.
pub fn render_verification(
    display_name: &str,
    token: &str,
    domain: &str,
) -> (String, String) {
    let link = format!("https://{}/verify_email/{}", domain, token);
    let text = format!(
        "Hello {display_name},\n\nTo verify your email address, please open this link:\n\n{link}\n\nThanks,\n\nThe PieFed Team\n"
    );
    let html = format!(
        "<p style=\"margin-bottom: 0;\"><a href=\"https://{domain}/\"><img src=\"https://{domain}/static/images/piefed_logo_icon_t_75.png\" style=\"max-width: 100%; margin-bottom: 20px;\" width=\"50\" height=\"50\" alt=\"PieFed logo\" /></a></p>\n\
<p>Hi {display_name},</p>\n\
<p><a href=\"{link}\">Please click this link to verify your email address</a>.</p>\n\
<p>Alternatively, you can paste the following link in your browser's address bar:</p>\n\
<p>{link}</p>\n\
<p>Thanks,</p>\n\
<p>The PieFed Team</p>\n"
    );
    (text, html)
}

fn build_verification_message(
    site_name: &str,
    from: &str,
    to: &str,
    display_name: &str,
    token: &str,
    domain: &str,
) -> Result<Message, String> {
    let (text, html) = render_verification(display_name, token, domain);
    let from_mailbox: Mailbox = match from.parse::<Mailbox>() {
        Ok(m) => m,
        Err(_) => Mailbox::new(
            Some(site_name.to_string()),
            from.parse().map_err(|e| format!("invalid MAIL_FROM: {e}"))?,
        ),
    };
    let to_mailbox: Mailbox = to
        .parse()
        .map_err(|e| format!("invalid recipient address: {e}"))?;
    Message::builder()
        .from(from_mailbox)
        .to(to_mailbox)
        .subject("[PieFed] Please verify your email address")
        .multipart(MultiPart::alternative_plain_html(text, html))
        .map_err(|e| format!("build message: {e}"))
}

/// Send the verification email for `user_id`. Returns whether an SMTP send was
/// actually performed and accepted. Never propagates transport errors: account
/// creation must not fail because mail is down (upstream queues the task).
pub async fn send_verification_email(pool: &PgPool, user_id: i64) -> AppResult<bool> {
    let some: Option<(String, Option<String>, Option<String>, Option<bool>)> = sqlx::query_as(
        r#"SELECT user_name, email, verification_token, verified FROM "user" WHERE id = $1"#,
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await?;
    let Some((display_name, email, token, verified)) = some else {
        return Ok(false);
    };
    if verified.unwrap_or(false) {
        return Ok(false);
    }
    let Some(email) = email.filter(|e| !e.trim().is_empty()) else {
        return Ok(false);
    };
    let token = token.unwrap_or_default();
    let server = env::var("MAIL_SERVER").unwrap_or_default().trim().to_string();
    if server.is_empty() || token.is_empty() {
        return Ok(false);
    }
    let port: u16 = env::var("MAIL_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(25);
    let use_tls = env_bool("MAIL_USE_TLS", false);
    let from = env::var("MAIL_FROM")
        .ok()
        .filter(|f| !f.trim().is_empty())
        .unwrap_or_else(|| format!("noreply@{}", domain_for_links()));
    let site_name: String =
        sqlx::query_scalar("SELECT COALESCE(site_name, 'PieFed') FROM settings ORDER BY id LIMIT 1")
            .fetch_optional(pool)
            .await?
            .unwrap_or_else(|| "PieFed".to_string());
    let domain = env::var("DOMAIN")
        .or_else(|_| env::var("PUBLIC_URL"))
        .unwrap_or_else(|_| "localhost".to_string());
    let domain = domain
        .replace("https://", "")
        .replace("http://", "")
        .trim_end_matches('/')
        .to_string();

    let message = match build_verification_message(
        &site_name,
        &from,
        &email,
        &display_name,
        &token,
        &domain,
    ) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("verification email not sent: {e}");
            return Ok(false);
        }
    };
    let builder = if use_tls {
        AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&server)
    } else {
        AsyncSmtpTransport::<Tokio1Executor>::relay(&server)
    };
    let mut builder = match builder {
        Ok(b) => b.port(port).timeout(Some(Duration::from_secs(10))),
        Err(e) => {
            eprintln!("verification email transport error: {e}");
            return Ok(false);
        }
    };
    let username = env::var("MAIL_USERNAME").unwrap_or_default();
    let password = env::var("MAIL_PASSWORD").unwrap_or_default();
    if !username.is_empty() {
        builder = builder.credentials(Credentials::new(username, password));
    }
    let mailer = builder.build();
    match mailer.send(message).await {
        Ok(_) => Ok(true),
        Err(e) => {
            eprintln!("verification email send failed: {e}");
            Ok(false)
        }
    }
}

fn domain_for_links() -> String {
    env::var("DOMAIN")
        .or_else(|_| env::var("PUBLIC_URL"))
        .unwrap_or_else(|_| "localhost".to_string())
        .replace("https://", "")
        .replace("http://", "")
        .trim_end_matches('/')
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verification_templates_match_upstream_text_and_link() {
        let (text, html) = render_verification("Alice", "tok-123", "piefed.example");
        assert!(text.contains("Hello Alice,"));
        assert!(text.contains("https://piefed.example/verify_email/tok-123"));
        assert!(text.ends_with("The PieFed Team\n"));
        assert!(html.contains("Please click this link to verify your email address"));
        assert!(html.contains("https://piefed.example/verify_email/tok-123"));
    }

    #[test]
    fn message_has_upstream_subject_sender_and_recipient() {
        let msg = build_verification_message(
            "PieFed",
            "noreply@piefed.example",
            "alice@example.org",
            "Alice",
            "tok-123",
            "piefed.example",
        )
        .expect("message builds");
        let formatted = String::from_utf8(msg.formatted()).unwrap();
        assert!(formatted.contains("Subject: [PieFed] Please verify your email address"));
        assert!(formatted.contains("To: alice@example.org"));
        assert!(formatted.contains("verify_email/tok-123"));
        assert!(formatted.contains("text/plain"));
        assert!(formatted.contains("text/html"));
    }
}
