# syntax=docker/dockerfile:1
# =============================================================================
# PieFed-RS — Multi-stage Docker build with cargo-chef layer caching
# =============================================================================

# ---------------------------------------------------------------------------
# Stage 1: Chef (dependency caching)
# ---------------------------------------------------------------------------
FROM rust:1.82-slim AS chef
RUN cargo install cargo-chef
WORKDIR /app

# ---------------------------------------------------------------------------
# Stage 2: Planner (generate the recipe)
# ---------------------------------------------------------------------------
FROM chef AS planner
COPY . .
RUN cargo chef prepare --recipe-path recipe.json

# ---------------------------------------------------------------------------
# Stage 3: Builder (cook deps + build release)
# ---------------------------------------------------------------------------
FROM chef AS builder

# System deps needed at compile time (OpenSSL, pkg-config for reqwest/tls)
RUN apt-get update && apt-get install -y \
    pkg-config \
    libssl-dev \
    && rm -rf /var/lib/apt/lists/*

# Cook dependencies first (cached unless Cargo.toml / Cargo.lock change)
COPY --from=planner /app/recipe.json recipe.json
RUN cargo chef cook --release --recipe-path recipe.json

# Now copy the actual source and build the binary
COPY . .
RUN cargo build --release --bin ferrisfeed-backend

# ---------------------------------------------------------------------------
# Stage 4: Runtime (minimal image)
# ---------------------------------------------------------------------------
FROM debian:bookworm-slim AS runtime

RUN apt-get update && apt-get install -y \
    ca-certificates \
    libssl3 \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd -r piefed && useradd -r -g piefed -d /app -s /sbin/nologin piefed

WORKDIR /app

# Copy the compiled binary from the builder
COPY --from=builder /app/target/release/ferrisfeed-backend /app/ferrisfeed-backend

# Copy database migrations (needed at runtime by sqlx::migrate!)
COPY --from=builder /app/migrations ./migrations

# Create upload directory
RUN mkdir -p /app/uploads && chown -R piefed:piefed /app

# Run as non-root
USER piefed

EXPOSE 8006

ENV RUST_LOG=info

CMD ["/app/ferrisfeed-backend"]
