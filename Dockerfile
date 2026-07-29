# Build stage
FROM rust:1.97-slim as builder

WORKDIR /app
COPY . .

# Install dependencies
RUN apt-get update && apt-get install -y \
    pkg-config \
    libssl-dev \
    && rm -rf /var/lib/apt/lists/*

# Build backend
RUN cargo build --release --bin ferrisfeed-backend

# Runtime stage
FROM debian:bookworm-slim

RUN apt-get update && apt-get install -y \
    ca-certificates \
    libssl3 \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /app
COPY --from=builder /app/target/release/ferrisfeed-backend .
COPY --from=builder /app/migrations ./migrations

EXPOSE 8080

CMD ["./ferrisfeed-backend"]
