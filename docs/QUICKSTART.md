# QUICKSTART.md — Quick Reference for FerrisFeed

## One-Line Commands

```bash
# Build
cargo build -p ferrisfeed-backend

# Run
DATABASE_URL="postgres://postgres@localhost/ferrisfeed_test" cargo run -p ferrisfeed-backend

# Test
cargo test -p ferrisfeed-tests

# Check
cargo check -p ferrisfeed-backend
```

## Test the API

```bash
# Health
curl http://localhost:8080/api/health

# Register
curl -X POST http://localhost:8080/api/auth/register \
  -H "Content-Type: application/json" \
  -d '{"username":"test","email":"test@example.com","password":"pass123"}'

# Login
curl -X POST http://localhost:8080/api/auth/login \
  -H "Content-Type: application/json" \
  -d '{"username":"test","password":"pass123"}'

# Create community
curl -X POST http://localhost:8080/api/communities \
  -H "Content-Type: application/json" \
  -d '{"name":"mycommunity","title":"My Community"}'

# List communities
curl http://localhost:8080/api/communities

# Create post (need community_id from above)
curl -X POST http://localhost:8080/api/posts \
  -H "Content-Type: application/json" \
  -d '{"title":"Hello World","body":"First post!","community_id":"<ID>"}'
```

## Project Structure

```
FerrisFeed/
├── CONTEXT.md          # Full context for AI agents (start here)
├── AGENTS.md           # Instructions for AI agents
├── ARCHITECTURE.md     # Technical architecture
├── DESIGN.md           # Design decisions
├── API_REFERENCE.md    # Complete API reference
├── QUICKSTART.md       # This file
├── backend/            # Rust/Axum backend
│   └── src/            # 28 modules, ~3000 lines
├── frontend/           # Leptos frontend (skeleton)
├── migrations/         # SQL schema
└── tests/              # Integration tests
```

## Key Files

| File | Purpose |
|------|---------|
| `backend/src/main.rs` | Server entry, all routes |
| `backend/src/auth.rs` | Registration, login |
| `backend/src/post.rs` | Post CRUD |
| `backend/src/community.rs` | Community CRUD |
| `migrations/000_clean_schema.sql` | Database schema |
| `tests/integration/api_tests.rs` | Integration tests |

## Environment Variables

```bash
DATABASE_URL=postgres://user:***@host/dbname  # Required
RUST_LOG=info                                   # Optional logging
```

## Common Issues

**Server won't start**: Check PostgreSQL is running (`pg_isready`)
**FK violations**: Register users first, use returned IDs
**Type mismatch**: All IDs are TEXT, not UUID
**Route errors**: Use `{param}` not `:param` (Axum 0.8)
