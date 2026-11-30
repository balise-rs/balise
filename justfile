# Repository commands. `just --list` shows them.

# Check, tag the current commit, push it and publish the crates: `just publish 0.1.0-alpha.2`
publish version remote="public":
    cargo run --quiet -p release -- {{version}} {{remote}}

# The tests of the database on PostgreSQL too, in a container removed afterwards, with TLS
# by the image's own certificate, and `pg_stat_statements` for `./app report`
test-postgres *args:
    #!/usr/bin/env bash
    set -u
    docker run --rm -d --name balise-test-postgres -e POSTGRES_PASSWORD=balise -p 127.0.0.1:55432:5432 postgres:18 \
        -c ssl=on -c ssl_cert_file=/etc/ssl/certs/ssl-cert-snakeoil.pem -c ssl_key_file=/etc/ssl/private/ssl-cert-snakeoil.key \
        -c shared_preload_libraries=pg_stat_statements > /dev/null
    until docker exec balise-test-postgres pg_isready -U postgres -h 127.0.0.1 > /dev/null 2>&1; do sleep 0.5; done
    BALISE_TEST_POSTGRES=postgres://postgres:balise@127.0.0.1:55432/postgres cargo test -p balise-orm -p balise -- {{args}}
    status=$?
    docker rm -f balise-test-postgres > /dev/null
    exit $status

# The tests of the front end too: the hooks of React, and a project's front end built. Needs
# Node and pnpm
test-frontend *args:
    TEST_BALISE_FRONTEND=1 cargo test -p balise-ts -p balise-cli -- {{args}}

# `balise build` on a new project, and the image it builds run. Needs Docker and the network
test-build *args:
    TEST_BALISE_DOCKER=1 cargo test -p balise-cli --test build -- {{args}}

# `balise page` on a new project in `balise dev`, its pages rendered in the headless browser.
# Needs Docker and the network
test-browser *args:
    TEST_BALISE_BROWSER=1 cargo test -p balise-cli --test browser -- {{args}}

# The names of the most downloaded npm packages and crates, which `balise add` compares
# names with. Needs curl and the network
popular:
    cargo run --quiet -p popular

# The agent evaluation: each task of tools/agent-eval/tasks/ run headless on a new project,
# with each model, then read by an agent: `just eval`, or `just eval --version 0.1.0-alpha.7`
# for a published version. Needs Claude Code, Docker, and its usage: an hour or two of it
eval *args:
    cargo run --quiet --release -p agent-eval -- {{args}}
