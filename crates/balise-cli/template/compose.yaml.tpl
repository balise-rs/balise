# The dev environment, run by `balise dev`: in the container, the supervisor rebuilds and
# restarts the app at each change. `balise dev` reads the port and the shutdown timeout
# from balise.toml, the port also from `BALISE_PORT` or `PORT`, and writes them in .env,
# which compose reads: `docker compose` works by hand too, with the values of the last
# `balise` command. Not for production.
services:
  app:
    build:
      context: .
      target: dev
{{#if published}}      args:
        BALISE_VERSION: ${BALISE_VERSION:?run `balise dev` once, which writes it in .env}
{{/if}}    init: true
{{#if postgres}}    depends_on:
      db:
        condition: service_healthy
{{/if}}    user: ${BALISE_DEV_USER:?run `balise dev` once, which writes it in .env}
{{#if front}}    networks:
      default:
        # The name `balise page`'s browser calls it by: `app` alone is a domain browsers
        # open over HTTPS only (`.app` is on their HSTS preload list).
        aliases:
          - dev-app
{{/if}}    ports:
      - 127.0.0.1:${BALISE_DEV_PORT:?run `balise dev` once, which writes it in .env}:${BALISE_DEV_PORT}
    environment:
      - CLICOLOR_FORCE
      # The settings the app declares (`#[derive(Settings)]`) are passed by `.balise/dev/compose.app.yaml`, which `balise dev` writes.
      # The port of `balise dev`: balise.toml's, or `BALISE_PORT` on the machine.
      - BALISE_PORT=${BALISE_DEV_PORT}
{{#if postgres}}      # The dev database, below. Elsewhere, its URL is a secret.
      - DATABASE_URL=postgres://balise:balise@db:5432/app
{{/if}}    # Longer than `shutdown.timeout`, so that the app stops cleanly.
    stop_grace_period: ${BALISE_DEV_STOP_GRACE:?run `balise dev` once, which writes it in .env}
    volumes:
      - .:/app
      # Kept between runs: without them, every start compiles everything again.
      - target:/app/target
      - registry:/usr/local/cargo/registry
      - git:/usr/local/cargo/git
{{#if local}}      # The local checkout of Balise (`--balise-path`), which the CLI is built from.
      - {{balise_path}}:{{balise_path}}:ro
{{/if}}{{#if plain_postgres}}
  # The dev database: its data stays in the `db` volume between runs.
  # The same major version either way, so the `db` volume stays when one replaces the other.
  db:
    image: postgres:19@sha256:4ea94de574c17f0372722806c949757050fbb1cd7648410fe45d6bba275cc00e
    environment:
      - POSTGRES_USER=balise
      - POSTGRES_PASSWORD=balise
      - POSTGRES_DB=app
    # PostgreSQL's fast shutdown ends with a checkpoint: Docker's 10 s default can kill it
    # mid-checkpoint, and the next start then replays its WAL (10 to 60 s).
    stop_grace_period: 60s
    healthcheck:
      test: ["CMD", "pg_isready", "-U", "balise", "-d", "app"]
      interval: 1s
      timeout: 3s
      retries: 30
      # Recovery after a crash is not a failure: its probes do not count for 2 minutes.
      start_period: 120s
    volumes:
      - db:/var/lib/postgresql
{{/if}}{{#if postgis}}
  # The dev database: its data stays in the `db` volume between runs.
  # The same major version either way, so the `db` volume stays when one replaces the other.
  db:
    image: postgis/postgis:19-3.7@sha256:094e684e5fb28521c4a476bb8507653ecfc03bcea54a696cd0d827f4cc08065a
    environment:
      - POSTGRES_USER=balise
      - POSTGRES_PASSWORD=balise
      - POSTGRES_DB=app
    # PostgreSQL's fast shutdown ends with a checkpoint: Docker's 10 s default can kill it
    # mid-checkpoint, and the next start then replays its WAL (10 to 60 s).
    stop_grace_period: 60s
    healthcheck:
      test: ["CMD", "pg_isready", "-U", "balise", "-d", "app"]
      interval: 1s
      timeout: 3s
      retries: 30
      # Recovery after a crash is not a failure: its probes do not count for 2 minutes.
      start_period: 120s
    volumes:
      - db:/var/lib/postgresql
{{/if}}{{#if front}}
  # The headless browser of `balise page`, started at its first use: it opens the app's
  # pages, `http://dev-app:<port>`, or those of `balise dev --native` on this machine. Its
  # port, for the CLI only, is one Docker chooses, on 127.0.0.1.
  browser:
    image: chromedp/headless-shell:158.0.8127.37@sha256:8c574e39f0db5c1d9efe7c472c6e0fcfc1d91ac0be70eb1dead0f2d52cf104cc
    ports:
      - 127.0.0.1::9222
    extra_hosts:
      - host.docker.internal:host-gateway
{{/if}}
  # Extra services: every other service starts with `balise dev`, and a service with
  # `build:` is also built as an image by `balise build` (`profiles:` keeps a service
  # out of both `balise dev` and `balise build`; `browser` is reserved for `balise page`).
  # Pass its URL to `app` in `environment:` as a setting
  # (e.g. `BALISE_RENDER_URL=http://render:8080`):
  # render:
  #   build: ./services/render
  #   expose:
  #     - "8080"

volumes:
  target:
  registry:
  git:
{{#if postgres}}  db:
{{/if}}
