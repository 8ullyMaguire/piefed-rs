# Photon Frontend Configuration for FerrisFeed

## Environment Variables

Create `.env` in the Photon directory:

```bash
cat > ~/code/js/photon/.env << 'EOF'
PUBLIC_INSTANCE_URL=https://piefed-api.polarisocial.xyz
PUBLIC_INSTANCE_TYPE=piefedalpha
EOF
```

## Build and Deploy

```bash
cd ~/code/js/photon

# Install dependencies
npm install

# Build for production
npm run build

# Serve on port 8010
npx serve -s build -l 8010
```

## Docker Deployment (Alternative)

Add to FerrisFeed docker-compose.yml:

```yaml
  frontend:
    image: node:20-alpine
    container_name: photon-frontend
    restart: unless-stopped
    working_dir: /app
    volumes:
      - ../js/photon:/app
    ports:
      - "8010:8010"
    command: sh -c "npm install && npm run build && npx serve -s build -l 8010"
    networks:
      - pyfedi
```

## Cloudflare Tunnel Route

```
piefed.polarisocial.xyz → http://localhost:8010
```

## Verify

```bash
# Test frontend
curl -I https://piefed.polarisocial.xyz

# Test backend API
curl https://piefed-api.polarisocial.xyz/api/health
```
