# Deploying SocraSeek on Render's free tier

One free **web service** (the API and the background worker run in the same process) + one free
**Key Value** (Redis) + an **external Postgres** + a **Cloudflare R2** bucket. The frontend stays
where it is (Vercel etc.).

## What the free tier does to you (from Render's own docs, checked Dec 2026)

| Limit | Effect on SocraSeek |
|---|---|
| Web service spins down after 15 min without inbound traffic; waking takes about a minute | The first visit after a quiet spell is slow. Everyone after that is fast. |
| 750 free instance hours per month per workspace; spun-down time is free | One always-on service (about 744 h) just fits. A second free web service would not. |
| No persistent disk | We never write to local disk: uploads go to R2 and are deleted once the questions exist. |
| Free Postgres expires **30 days** after creation (14 days grace, then deleted) | **Do not use it.** Use Neon (or Supabase) instead. |
| Free Key Value is in-memory, lost on restart | Job queue and rate-limit counters reset on restart. `RECOVER_ON_BOOT=true` re-enqueues every unfinished document at start-up, and the DB is the source of truth, so no study set is lost. |
| Render may restart the service at any time | Same recovery path. A job interrupted mid-way is simply run again. |
| Outbound ports 25/465/587 blocked | Fine: Brevo is called over HTTPS. |
| Build minutes are limited | Build the image on GitHub Actions (included workflow) and let Render only pull it. |

## 1. Accounts and keys

* **Neon** (neon.tech): create a project, copy the connection string, make sure it ends in `?sslmode=require`.
* **Cloudflare R2**: create a bucket (private), create an API token with read/write on it, note the account-id endpoint
  `https://<account-id>.r2.cloudflarestorage.com`. No CORS needed: the browser never talks to R2 any more.
* **Gemini**: key from Google AI Studio. Free-tier keys are rate limited; that is why `GEMINI_CONCURRENCY=2`.
* **Bachs**, **Brevo** (sender domain verified), **OCR.space**, **Google client id**: as before. All optional except Bachs if you sell plans.

## 2. Publish the image

1. Push this folder to a GitHub repo (branch `main`). The `image` workflow builds and pushes
   `ghcr.io/<you>/socraseek-api:latest`.
2. GitHub -> your profile -> Packages -> `socraseek-api` -> Package settings -> **make it public** (so Render can pull without credentials),
   or add registry credentials in Render.

## 3. Create the services on Render

Option A, Blueprint: New -> Blueprint -> pick the repo; edit `image.url` in `render.yaml` first. Fill the `sync: false` variables when asked.
Option B, by hand: New -> Web Service -> "Existing image" -> the GHCR URL, instance type **Free**, region **Frankfurt**,
health check path `/readyz`; New -> Key Value -> **Free**, then use its *internal* URL as `REDIS_URL`.

Environment variables (the Blueprint sets the first block for you):

```
WORKER_CONCURRENCY=1  MAX_CONCURRENT_UPLOADS=3  GEMINI_CONCURRENCY=2  DB_MAX_CONNECTIONS=5
RECOVER_ON_BOOT=true  COOKIE_SECURE=true  TRUSTED_PROXY_HOPS=1  RUST_LOG=info

DATABASE_URL=postgres://...neon.tech/neondb?sslmode=require
REDIS_URL=<internal URL of the Key Value instance>
JWT_SECRET=<openssl rand -hex 32>
FRONTEND_URL=https://socraseek.com
ALLOWED_ORIGINS=https://socraseek.com,https://www.socraseek.com
COOKIE_DOMAIN=.socraseek.com
S3_ENDPOINT=https://<account-id>.r2.cloudflarestorage.com   S3_BUCKET=...   S3_ACCESS_KEY=...   S3_SECRET_KEY=...
GEMINI_API_KEY=...  BACHS_API_KEY=...  BACHS_WEBHOOK_SECRET=...  BREVO_API_KEY=...  EMAIL_FROM=noreply@socraseek.com
OCR_API_KEY=...  GOOGLE_CLIENT_ID=...
```

Migrations run automatically on start-up.

## 4. Custom domain for the API (required)

Login uses HttpOnly cookies. If the site is `socraseek.com` and the API is `socraseek-api.onrender.com`, browsers treat the cookies as
third-party and block them (Safari always, Chrome increasingly). So:

1. Render -> the service -> Settings -> Custom Domains -> add `api.socraseek.com`, create the CNAME it shows.
2. Frontend build variable: `VITE_API_ORIGIN=https://api.socraseek.com`.
3. `COOKIE_DOMAIN=.socraseek.com` and `ALLOWED_ORIGINS` must list the exact frontend origin(s).

## 5. Bachs and Google

* Bachs dashboard -> create a webhook endpoint at `https://api.socraseek.com/api/v1/payments/webhook` subscribed to `collection.succeeded`, `checkout.completed` and `checkout.expired`; copy its signing secret into `BACHS_WEBHOOK_SECRET`. The buyer returns to the frontend's `/payment/success?checkout_id=...`.
* Google: add the frontend origin to the OAuth client's authorised JavaScript origins.

## 6. Check it

```
curl https://api.socraseek.com/readyz        # {"status":"ready"}
```
Then register, verify the email, upload a document and watch the progress bar. In the Render log you should see `migrations applied`.

## Things to know

* **Cold starts.** The frontend should tolerate a slow first request. If it bothers you, an external uptime pinger every ~10 minutes keeps the service awake;
  that spends the 750 hours but a single service fits. Treat it as optional.
* **Neon also idles** its compute when unused; the first query after a quiet spell can take about a second. The pool's 5 s acquire timeout covers it.
* **Gemini free-tier limits** can slow big documents: a 100k-character document is about 12 model calls. The client retries with back-off; a failed job is
  retried by the queue and refunded if it ultimately fails.
* **When you outgrow it:** Render's paid instance removes the spin-down; `deploy/vps/` still holds the Docker Compose + Caddy setup for a VPS.
