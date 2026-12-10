# Repository commands. `just --list` shows them.

# What a change passes before it is submitted, as CI runs it: format, lints, tests, feature
# combinations, and the versions the repository pins checked within a month
check:
    cargo fmt --check
    cargo clippy --all-targets -- -D warnings
    cargo test
    cargo hack check --feature-powerset --depth 2
    cargo run --quiet -p freshness

# The versions the repository pins, each with the latest one: `just freshness report` for the
# list, `just freshness done` once the pass is done. Fails a month after the last pass. Needs
# curl and the network for the latest versions
freshness *args:
    cargo run --quiet -p freshness -- {{args}}

# Check, tag the current commit, push it and publish the crates: `just publish 0.1.0-beta.1`
publish version remote="public":
    cargo run --quiet -p release -- {{version}} {{remote}}

# The tests of the database on PostgreSQL too, in a container removed afterwards, with TLS
# by the image's own certificate, `pg_stat_statements` for `./app report`, and PostGIS for geographic types
test-postgres *args:
    #!/usr/bin/env bash
    set -u
    # The PostGIS image of `balise new --db postgis`: one pin, in the template
    image=$(sed -n 's/^ *image: \(postgis\/postgis:[^ ]*\)$/\1/p' crates/balise-cli/template/compose.yaml.tpl)
    test -n "$image" || { echo "no PostGIS image in compose.yaml.tpl" >&2; exit 1; }
    docker run --rm -d --name balise-test-postgres -e POSTGRES_PASSWORD=balise -p 127.0.0.1:55432:5432 "$image" \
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

# `balise add postgis` on a real dev database: the data stays, a failed check is undone, and
# the PostgreSQL and PostGIS images of the template are on the same Debian release. Needs
# Docker and the network
test-postgis *args:
    TEST_BALISE_DOCKER=1 cargo test -p balise-cli --test postgis_docker -- {{args}}

# `balise page` on a new project in `balise dev`, its pages rendered in the headless browser.
# Needs Docker and the network
test-browser *args:
    TEST_BALISE_BROWSER=1 cargo test -p balise-cli --test browser -- {{args}}

# The names of the most downloaded npm packages and crates, which `balise add` compares
# names with. Needs curl and the network
popular:
    cargo run --quiet -p popular

# The agent evaluation: each task of tools/agent-eval/tasks/ run headless on a new project,
# with each model, then read by an agent: `just eval`, or `just eval --version 0.1.0-beta.1`
# for a published version; `--long` runs the long session with Opus too. Needs Claude Code,
# Docker, and its usage: an hour or two of it
eval *args:
    cargo run --quiet --release -p agent-eval -- {{args}}
