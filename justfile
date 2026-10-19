# Repository commands. `just --list` shows them.

# Check, tag the current commit, push it and publish the crates: `just publish 0.1.0-alpha.2`
publish version remote="public":
    cargo run --quiet -p release -- {{version}} {{remote}}

# The tests of the database on PostgreSQL too, in a container removed afterwards
test-postgres *args:
    #!/usr/bin/env bash
    set -u
    docker run --rm -d --name balise-test-postgres -e POSTGRES_PASSWORD=balise -p 127.0.0.1:55432:5432 postgres:18 > /dev/null
    until docker exec balise-test-postgres pg_isready -U postgres -h 127.0.0.1 > /dev/null 2>&1; do sleep 0.5; done
    BALISE_TEST_POSTGRES=postgres://postgres:balise@127.0.0.1:55432/postgres cargo test -p balise-orm -p balise -- {{args}}
    status=$?
    docker rm -f balise-test-postgres > /dev/null
    exit $status
