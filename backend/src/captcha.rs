//! Captcha generation and one-shot verification (pyfedi `create_captcha` /
//! `decode_captcha`, app/utils.py). Upstream stores the code in Redis for 30
//! minutes; this port stores the same transient challenge in Postgres.

use base64::{engine::general_purpose::STANDARD, Engine as _};
use rand::Rng;
use serde_json::{json, Value};
use sqlx::PgPool;

use crate::error::AppResult;

const CHARS: &[u8] = b"2345689";

fn random_code(len: usize) -> String {
    let mut rng = rand::thread_rng();
    (0..len)
        .map(|_| CHARS[rng.gen_range(0..CHARS.len())] as char)
        .collect()
}

/// 5x7 bitmap for the captcha alphabet (2-9). One byte per row, bit 4 is left.
fn glyph(ch: char) -> [u8; 7] {
    match ch {
        '2' => [0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b10000, 0b11111],
        '3' => [0b01110, 0b10001, 0b00001, 0b00110, 0b00001, 0b10001, 0b01110],
        '4' => [0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010],
        '5' => [0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110],
        '6' => [0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110],
        '8' => [0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110],
        '9' => [0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100],
        _ => [0; 7],
    }
}

fn render_png(code: &str) -> Vec<u8> {
    let scale = 5usize;
    let width = 150usize;
    let height = 60usize;
    let mut pixels = vec![255u8; width * height * 3];
    let mut rng = rand::thread_rng();
    // A little background noise so a solid-colour crop is not enough.
    for _ in 0..180 {
        let x = rng.gen_range(0..width);
        let y = rng.gen_range(0..height);
        let i = (y * width + x) * 3;
        let v = rng.gen_range(150..240);
        pixels[i] = v;
        pixels[i + 1] = v;
        pixels[i + 2] = v;
    }
    let glyph_w = 5 * scale;
    let gap = 8;
    let total = code.len() * glyph_w + (code.len().saturating_sub(1)) * gap;
    let start_x = width.saturating_sub(total) / 2;
    let start_y = (height - 7 * scale) / 2;
    for (idx, ch) in code.chars().enumerate() {
        let rows = glyph(ch);
        let ox = start_x + idx * (glyph_w + gap);
        for (ry, bits) in rows.iter().enumerate() {
            for rx in 0..5 {
                if bits & (1 << (4 - rx)) != 0 {
                    for sy in 0..scale {
                        for sx in 0..scale {
                            let x = ox + rx * scale + sx;
                            let y = start_y + ry * scale + sy;
                            if x < width && y < height {
                                let i = (y * width + x) * 3;
                                pixels[i] = 10;
                                pixels[i + 1] = 10;
                                pixels[i + 2] = 10;
                            }
                        }
                    }
                }
            }
        }
    }
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width as u32, height as u32);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().expect("png header");
        writer.write_image_data(&pixels).expect("png data");
    }
    out
}

/// Simple audible, deterministic-per-code WAV: one short sine tone per digit,
/// with pitch derived from the character. Enough for the audio alternative the
/// response advertises; real deployments can swap in a richer renderer without
/// changing the store or the one-shot verification.
fn render_wav(code: &str) -> Vec<u8> {
    let sample_rate = 8000u32;
    let per_char = 900usize; // 112ms per character at 8 kHz
    let gap = 250usize;
    let total_samples = code.len() * (per_char + gap);
    let mut pcm: Vec<i16> = Vec::with_capacity(total_samples);
    for ch in code.chars() {
        let digit = ch.to_digit(10).unwrap_or(2) as u32;
        let freq = 420.0 + digit as f64 * 55.0;
        for i in 0..per_char {
            let t = i as f64 / sample_rate as f64;
            let envelope = (i as f64 / 200.0).min(1.0) * ((per_char - i) as f64 / 300.0).min(1.0);
            let sample = (2.0 * std::f64::consts::PI * freq * t).sin() * envelope * 0.45;
            pcm.push((sample * i16::MAX as f64) as i16);
        }
        for _ in 0..gap {
            pcm.push(0);
        }
    }
    let data_len = (pcm.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&(sample_rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for s in pcm {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

/// Generate a captcha and persist its code for 30 minutes.
pub async fn create(pool: &PgPool) -> AppResult<Value> {
    let code = random_code(4);
    let bytes: [u8; 12] = rand::thread_rng().gen();
    let uuid: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    sqlx::query(
        r#"
        INSERT INTO captcha_challenge (uuid, code, expires_at)
        VALUES ($1, $2, NOW() + INTERVAL '30 minutes')
        ON CONFLICT (uuid) DO UPDATE SET code = EXCLUDED.code, expires_at = EXCLUDED.expires_at
        "#,
    )
    .bind(&uuid)
    .bind(&code)
    .execute(pool)
    .await?;
    // Opportunistic cleanup; the table only holds live challenges.
    let _ = sqlx::query("DELETE FROM captcha_challenge WHERE expires_at < NOW()")
        .execute(pool)
        .await;
    Ok(json!({
        "png": STANDARD.encode(render_png(&code)),
        "wav": STANDARD.encode(render_wav(&code)),
        "uuid": uuid,
    }))
}

fn valid_uuid(uuid: &str) -> bool {
    uuid.len() == 24 && uuid.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Verify and consume a captcha. Mirrors upstream's regex check, case-
/// insensitive comparison, and one-shot delete even on a wrong answer.
pub async fn decode(pool: &PgPool, uuid: &str, code: &str) -> AppResult<bool> {
    if !valid_uuid(uuid) {
        return Ok(false);
    }
    let row: Option<(String, bool)> = sqlx::query_as(
        r#"
        DELETE FROM captcha_challenge
        WHERE uuid = $1
        RETURNING code, expires_at > NOW()
        "#,
    )
    .bind(uuid)
    .fetch_optional(pool)
    .await?;
    Ok(match row {
        Some((saved, live)) => live && saved.eq_ignore_ascii_case(code),
        None => false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn png_and_wav_are_well_formed() {
        let png = render_png("2348");
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        assert!(png.len() > 100);
        let wav = render_wav("2348");
        assert_eq!(&wav[..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(&wav[36..40], b"data");
    }

    #[test]
    fn uuid_validation_matches_upstream_24_hex() {
        assert!(valid_uuid("0123456789abcdef01234567"));
        assert!(valid_uuid("ABCDEF0123456789abcdef01"));
        assert!(!valid_uuid("0123456789abcdef0123456"));
        assert!(!valid_uuid("zzzzzzzzzzzzzzzzzzzzzzzz"));
    }
}
