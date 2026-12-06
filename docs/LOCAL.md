# Running locally

```bash
docker run -d --name sx-pg -p 5432:5432 -e POSTGRES_USER=socraseek -e POSTGRES_PASSWORD=devpass -e POSTGRES_DB=socraseek postgres:16
docker run -d --name sx-redis -p 6379:6379 redis:7
docker run -d --name sx-minio -p 9000:9000 -p 9001:9001 minio/minio server /data --console-address ":9001"   # then create the bucket in :9001

cp .env.example .env     # use the local values below
set -a; source .env; set +a
cargo run -- migrate
cargo run                # API + worker on :8080
curl localhost:8080/readyz
```

Local `.env` values: `DATABASE_URL=postgres://socraseek:devpass@localhost:5432/socraseek`, `REDIS_URL=redis://localhost:6379`,
`FRONTEND_URL=http://localhost:5173`, `ALLOWED_ORIGINS=http://localhost:5173`, `COOKIE_SECURE=false` (no HTTPS locally; leave `COOKIE_DOMAIN` unset),
`TRUSTED_PROXY_HOPS=0`, `S3_ENDPOINT=http://localhost:9000`, `S3_ACCESS_KEY/SECRET=minioadmin`, your real `GEMINI_API_KEY`, and optionally a Bachs **sandbox** key (`BACHS_API_KEY`); without it the app runs and only checkout is disabled.

Without `BREVO_API_KEY` no email is sent: read the verification link from the `email_tokens`/log, or add a Brevo key.
`cargo test` runs the unit tests. `tests/integration/*.py` drive a running stack with `mock_gemini.py` standing in for Gemini
(`GEMINI_BASE_URL=http://127.0.0.1:5056`).
