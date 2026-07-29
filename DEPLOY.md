# DEPLOY.md — Deploy pyfedi-rs to Orange Pi

## Subdomain Suggestions

| Service | Subdomain | Purpose |
|---------|-----------|---------|
| **Backend (API)** | `rs.piefed.social` | Rust API server (port 8080) |
| **Frontend** | `piefed.social` | Photon SvelteKit UI (port 8000) |

**Alternative options:**
- `api.piefed.social` + `app.piefed.social`
- `rust.piefed.social` + `photon.piefed.social`
- `backend.piefed.social` + `frontend.piefed.social`

## Prerequisites

- Orange Pi 5 (192.168.1.X)
- Docker + Docker Compose
- PostgreSQL (already running on Orange Pi)
- Domain name with DNS configured
- Cloudflare Tunnel or Nginx reverse proxy

## Architecture

```
Internet → Cloudflare Tunnel → Orange Pi:8000 (nginx) → Photon frontend
                             → Orange Pi:8080 (pyfedi-rs API)
                             → PostgreSQL (192.168.1.Y:5432)
```

## Step 1: Clone Repository to Orange Pi

```bash
# SSH into Orange Pi
ssh -p 2222 git@<server-ip>

# Create directory
mkdir -p /path/to/rust-projects
cd /path/to/rust-projects

# Clone (or copy) pyfedi-rs
git clone https://git.polarisocial.xyz/hirrolot/pyfedi-rs.git
cd pyfedi-rs
```

## Step 2: Prepare Docker Environment

```bash
# Create .env.docker
cat > .env.docker << 'EOF'
# Database
DATABASE_URL=postgres://pyfedi_rs:izCx6NAgT6JIh9njfOIKXY2AwtvuyakgkJUAsf0nlChQkDQrqx@192.168.1.Y:5432/pyfedi_rs

# Server
SERVER_NAME=rs.piefed.social
SECRET_KEY=$(openssl rand -hex 32)
RUST_LOG=info

# Ports
BACKEND_PORT=8080
EOF

# Create docker-compose.yml
cat > docker-compose.yml << 'EOF'
version: '3.8'

services:
  backend:
    build:
      context: .
      dockerfile: Dockerfile
    container_name: pyfedi-rs-backend
    restart: unless-stopped
    ports:
      - "${BACKEND_PORT:-8080}:8080"
    env_file:
      - .env.docker
    depends_on:
      - db
    networks:
      - pyfedi

  db:
    image: postgres:16-alpine
    container_name: pyfedi-rs-db
    restart: unless-stopped
    environment:
      POSTGRES_DB: pyfedi_rs
      POSTGRES_USER: pyfedi_rs
      POSTGRES_PASSWORD: izCx6NAgT6JIh9njfOIKXY2AwtvuyakgkJUAsf0nlChQkDQrqx
    volumes:
      - pgdata:/var/lib/postgresql/data
    ports:
      - "5433:5432"
    networks:
      - pyfedi

volumes:
  pgdata:

networks:
  pyfedi:
    driver: bridge
EOF
```

## Step 3: Create Dockerfile

```dockerfile
# Build stage
FROM rust:1.78-slim as builder

WORKDIR /app
COPY . .

# Install dependencies
RUN apt-get update && apt-get install -y \
    pkg-config \
    libssl-dev \
    && rm -rf /var/lib/apt/lists/*

# Build backend
RUN cargo build --release --bin pyfedi-backend

# Runtime stage
FROM debian:bookworm-slim

RUN apt-get update && apt-get install -y \
    ca-certificates \
    libssl3 \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /app
COPY --from=builder /app/target/release/pyfedi-backend .
COPY --from=builder /app/migrations ./migrations

EXPOSE 8080

CMD ["./pyfedi-backend"]
```

## Step 4: Build and Start

```bash
# Build and start
export DOCKER_BUILDKIT=1
docker compose up --build -d

# View logs
docker logs -f pyfedi-rs-backend
```

## Step 5: Initialize Database

The migrations run automatically on startup. Verify:

```bash
# Check health
curl http://localhost:8080/api/health

# Should return: {"name":"pyfedi-rs","status":"ok","version":"1.7.0"}
```

## Step 6: Configure Nginx (Orange Pi)

Add to `/etc/nginx/sites-available/pyfedi`:

```nginx
# Backend API (rs.piefed.social)
server {
    listen 443 ssl http2;
    server_name piefed-api.polarisocial.xyz;

    ssl_certificate /etc/letsencrypt/live/piefed.social/fullchain.pem;
    ssl_certificate_key /etc/letsencrypt/live/piefed.social/privkey.pem;

    location / {
        proxy_pass http://127.0.0.1:8080;
        proxy_set_header Host $host;
        proxy_set_header X-Real-IP $remote_addr;
        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
        proxy_set_header X-Forwarded-Proto $scheme;
        
        # WebSocket support
        proxy_http_version 1.1;
        proxy_set_header Upgrade $http_upgrade;
        proxy_set_header Connection "upgrade";
    }
}

# Frontend (piefed.polarisocial.xyz)
server {
    listen 443 ssl http2;
    server_name piefed.polarisocial.xyz;

    ssl_certificate /etc/letsencrypt/live/piefed.social/fullchain.pem;
    ssl_certificate_key /etc/letsencrypt/live/piefed.social/privkey.pem;

    location / {
        proxy_pass http://127.0.0.1:8000;
        proxy_set_header Host $host;
        proxy_set_header X-Real-IP $remote_addr;
        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
        proxy_set_header X-Forwarded-Proto $scheme;
    }
}
```

Enable and reload:
```bash
sudo ln -s /etc/nginx/sites-available/pyfedi /etc/nginx/sites-enabled/
sudo nginx -t && sudo systemctl reload nginx
```

## Step 7: Configure Cloudflare Tunnel

Add to `~/.cloudflared/config.yml`:

```yaml
tunnel: <your-tunnel-id>
credentials-file: /home/user/.cloudflared/<tunnel-id>.json

ingress:
  # Backend API
  - hostname: piefed-api.polarisocial.xyz
    service: http://localhost:8080
    originRequest:
      noTLSVerify: true

  # Frontend
  - hostname: piefed.polarisocial.xyz
    service: http://localhost:8000
    originRequest:
      noTLSVerify: true

  # Catch-all
  - service: http_status:404
```

Restart tunnel:
```bash
sudo systemctl restart cloudflared
```

## Step 8: Deploy Photon Frontend

```bash
cd ~/code/js/photon

# Build for production
npm run build

# Serve with a static server (or nginx)
npx serve -s build -l 8000
```

Or add to docker-compose.yml:

```yaml
  frontend:
    image: node:20-alpine
    container_name: photon-frontend
    restart: unless-stopped
    working_dir: /app
    volumes:
      - ../js/photon:/app
    ports:
      - "8000:8000"
    command: sh -c "npm install && npm run build && npx serve -s build -l 8000"
    networks:
      - pyfedi
```

## Step 9: Configure Photon Frontend

Create `.env` in photon directory:

```bash
cat > ~/code/js/photon/.env << 'EOF'
PUBLIC_INSTANCE_URL=https://piefed-api.polarisocial.xyz
PUBLIC_INSTANCE_TYPE=piefedalpha
EOF
```

## Step 10: Verify Deployment

```bash
# Test backend
curl https://rs.piefed.social/api/health

# Test frontend
curl -I https://piefed.social

# Test registration
curl -X POST https://rs.piefed.social/api/auth/register \
  -H "Content-Type: application/json" \
  -d '{"username":"admin","email":"admin@piefed.social","password":"securepassword123"}'
```

## Maintenance

### Update pyfedi-rs
```bash
cd /path/to/rust-projects/pyfedi-rs
git pull
docker compose up --build -d
```

### View Logs
```bash
docker logs -f pyfedi-rs-backend
```

### Backup Database
```bash
docker exec pyfedi-rs-db pg_dump -U polaris pyfedi_rs > backup_$(date +%Y%m%d).sql
```

### Restart Services
```bash
docker compose restart
```

## Troubleshooting

### Backend won't start
- Check PostgreSQL: `pg_isready -h 192.168.1.Y`
- Check logs: `docker logs pyfedi-rs-backend`
- Verify DATABASE_URL in .env.docker

### Frontend can't connect
- Check CORS: Backend allows frontend origin
- Check proxy: Nginx/Cloudflare forwarding correctly
- Check network: Docker network connectivity

### Database connection refused
- Check PostgreSQL is running on 192.168.1.Y
- Check firewall rules
- Verify credentials in .env.docker

## Ports Summary

| Service | Internal | External |
|---------|----------|----------|
| Backend API | 8080 | 443 (via nginx/cloudflare) |
| Frontend | 8000 | 443 (via nginx/cloudflare) |
| PostgreSQL | 5432 | 5433 (local only) |
| SSH | 2222 | 2222 |
