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
    ports:
      - 127.0.0.1:${BALISE_DEV_PORT:?run `balise dev` once, which writes it in .env}:${BALISE_DEV_PORT}
    environment:
      - CLICOLOR_FORCE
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
{{/if}}{{#if postgres}}
  # The dev database: its data stays in the `db` volume between runs.
  db:
    image: postgres:18
    environment:
      - POSTGRES_USER=balise
      - POSTGRES_PASSWORD=balise
      - POSTGRES_DB=app
    healthcheck:
      test: ["CMD", "pg_isready", "-U", "balise", "-d", "app"]
      interval: 1s
      timeout: 3s
      retries: 30
    volumes:
      - db:/var/lib/postgresql
{{/if}}
volumes:
  target:
  registry:
  git:
{{#if postgres}}  db:
{{/if}}
