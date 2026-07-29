# FerrisFeed

**Enhanced** Rust port of [PieFed](https://codeberg.org/rimu/pyfedi), with extra features beyond the upstream baseline.

> **Pure port at [piefed-rs](https://git.polarisocial.xyz/hirrolot/piefed-rs)** — a faithful mirror of PieFed's functionality with no enhancements. Tagged `v0.1.0`–`v1.7`. Check it out if you want the unmodified port.

A federated social media platform backend built with Rust (Axum) + PostgreSQL.
Frontend: [Photon](https://github.com/Xyphyn/photon) (SvelteKit).

## Tag Namespace

- **`v*`** (e.g. `v2.0.0`) — FerrisFeed enhanced releases
- **`piefed-v*`** — reserved for the pure port at piefed-rs

## Quick Start

```bash
# Build and run
DATABASE_URL="postgres://postgres@localhost/ferrisfeed" cargo run -p ferrisfeed-backend

# Test
cargo test -p ferrisfeed-tests
```

## Features

- User auth with argon2 password hashing
- Communities, posts, comments with voting
- Emoji reactions, polls, hashtags
- Search, tags, events, modlog
- Media & video uploads
- Real-time chat (WebSocket)
- ActivityPub stubs (WebFinger, AP actors)
- RSS feeds
- Scheduled posts, favorites
- User profiles with pronouns & following

## Tech Stack

| Layer | Technology |
|-------|-----------|
| Framework | Axum 0.8 |
| Database | PostgreSQL + SQLx 0.8 |
| Auth | argon2 |
| Sessions | tower-sessions |
| Frontend | Leptos 0.8 (skeleton) + Photon (SvelteKit) |

For full documentation, see [docs/](docs/).

## Deploy

See [DEPLOY.md](docs/DEPLOY.md) for Orange Pi deployment instructions.

## License

AGPL-3.0
