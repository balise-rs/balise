# The images of this project. `dev`, built and run by `balise dev`: Rust at the version of
# rust-toolchain.toml, and the Balise CLI{{#if published}} of the project's version{{/if}}; the code is not in it, it is
# mounted when the container runs. The last stage, `prod`, built by `balise build`: the
# app's binary alone, in an image.
FROM rust:{{rust}}-slim AS dev
{{#if published}}
# The Balise CLI of the project's version, given by `balise dev`.
ARG BALISE_VERSION
RUN CARGO_HOME=/tmp/cargo cargo install balise-cli --version "=${BALISE_VERSION}" --locked --root /usr/local \
    && rm -rf /tmp/cargo
{{/if}}{{#if local}}
# `balise-cli` builds the CLI from the local checkout of Balise (`--balise-path`), mounted
# by compose, then runs it. The build is incremental, in the `target/` volume.
RUN printf '%s\n' '#!/bin/sh' 'set -e' \
    'install="cargo install --quiet --locked --path {{balise_path}}/crates/balise-cli --root /app/target/balise-cli --target-dir /app/target/balise-cli"' \
    '(cd / && { $install --offline 2>/dev/null || $install; })' \
    'exec /app/target/balise-cli/bin/balise-cli "$@"' \
    > /usr/local/bin/balise-cli && chmod +x /usr/local/bin/balise-cli
{{/if}}{{#if front}}
# Node and pnpm, for the front end: `balise dev` installs its packages and runs `pnpm dev`.
# npm installs pnpm without running any script, then pnpm's own alone puts its native
# binary in place of its launchers, which only a shell can run. pnpm keeps its store in
# `frontend/node_modules/`, on the mounted folder: kept between runs.
COPY --from=node:{{node}}-slim /usr/local/bin/node /usr/local/bin/
COPY --from=node:{{node}}-slim /usr/local/lib/node_modules/npm /usr/local/lib/node_modules/npm
RUN ln -s ../lib/node_modules/npm/bin/npm-cli.js /usr/local/bin/npm \
    && npm install --global --no-fund --no-audit --ignore-scripts pnpm@{{pnpm}} \
    && node /usr/local/lib/node_modules/pnpm/install.js \
    && rm -rf /usr/local/lib/node_modules/npm /usr/local/bin/npm /root/.npm
# Where pnpm writes its data, cache and state, for the user the container runs as.
ENV XDG_DATA_HOME=/tmp/pnpm/data XDG_CACHE_HOME=/tmp/pnpm/cache XDG_STATE_HOME=/tmp/pnpm/state
{{/if}}
WORKDIR /app
# The toolchain of rust-toolchain.toml, when it changed since the image's.
COPY rust-toolchain.toml ./
RUN rustup toolchain install

# Where the volumes go, writable by the user the container runs as.
RUN mkdir -p target "$CARGO_HOME/registry" "$CARGO_HOME/git" \
    && chmod 1777 target "$CARGO_HOME/registry" "$CARGO_HOME/git"

CMD ["balise-cli", "dev", "--inside"]
{{#if front}}
# The front end's production build, embedded in the binary: exactly the packages of
# pnpm-lock.yaml, built, then each file compressed beside it, gzip and brotli, by Node's own
# zlib, when it is worth it. Nothing of npm goes further.
FROM node:{{node}}-slim AS front
RUN npm install --global --no-fund --no-audit --ignore-scripts pnpm@{{pnpm}}
WORKDIR /app/frontend
COPY frontend/package.json frontend/pnpm-lock.yaml frontend/pnpm-workspace.yaml ./
RUN pnpm install --frozen-lockfile
COPY frontend/ ./
RUN pnpm build
RUN node --input-type=module <<'SCRIPT'
import { readdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { brotliCompressSync, constants, gzipSync } from "node:zlib";

const compressible = /\.(html|js|mjs|css|json|map|svg|txt|xml|webmanifest|wasm)$/;
const quality = { [constants.BROTLI_PARAM_QUALITY]: constants.BROTLI_MAX_QUALITY };
for (const entry of readdirSync("dist", { recursive: true, withFileTypes: true })) {
  const path = join(entry.parentPath, entry.name);
  if (!entry.isFile() || !compressible.test(path)) continue;
  const body = readFileSync(path);
  if (body.length < 1024) continue;
  for (const [extension, compressed] of [
    ["gz", gzipSync(body, { level: 9 })],
    ["br", brotliCompressSync(body, { params: quality })],
  ]) {
    if (compressed.length < body.length) writeFileSync(`${path}.${extension}`, compressed);
  }
}
SCRIPT
{{/if}}
# The binary: static (musl), for the architecture of the machine that builds it{{#if front}}, with the
# front end inside{{/if}}. Dependencies stay compiled between builds, in a cache of BuildKit.
FROM rust:{{rust}}-slim AS build
RUN apt-get update \
    && apt-get install --yes --no-install-recommends musl-tools \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /app
COPY rust-toolchain.toml ./
RUN rustup toolchain install && rustup target add "$(uname -m)-unknown-linux-musl"
# What the image needs besides: a `/tmp`, and `storage/` for the user the app runs as. Made
# before the code is copied, so that it stays in the cache.
RUN mkdir -p /image/tmp /image/storage && chmod 1777 /image/tmp
{{#if local}}# The local checkout of Balise (`--balise-path`), which `balise build` gives as the build
# context `balise`.
COPY --from=balise Cargo.toml Cargo.lock {{balise_path}}/
COPY --from=balise crates {{balise_path}}/crates
COPY --from=balise bench {{balise_path}}/bench
COPY --from=balise tools {{balise_path}}/tools
{{/if}}COPY . .
{{#if front}}COPY --from=front /app/frontend/dist frontend/dist
{{/if}}# The commit built, which `./app report` says: given by `balise build`.
ARG BALISE_COMMIT
{{#if local}}# The digest of the checkout's sources, given by `balise build`. Sources back to a state built
# before come with that build's dates, older than what cargo compiled since: they are touched
# when the digest is not the one built last, so that cargo compiles them again.
ARG BALISE_SOURCES
{{/if}}RUN --mount=type=cache,id={{name}}-target,target=/app/target \
    --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    target="$(uname -m)-unknown-linux-musl" \
{{#if local}}    && if [ "$(cat target/balise-sources 2>/dev/null)" != "$BALISE_SOURCES" ]; then \
        find {{balise_path}} -type f -exec touch {} +; fi \
{{/if}}    && cargo build --release --locked --target "$target" \
    && cp "target/$target/release/{{name}}" /{{name}}{{#if local}} \
    && echo "$BALISE_SOURCES" > target/balise-sources{{/if}}

# The binary alone, written to `target/balise/` by `balise build` when `build.output` is
# `binary`.
FROM scratch AS binary
COPY --from=build /{{name}} /{{name}}

# The production image: the binary, run by a user without rights, with the certificates of
# the system for outgoing TLS. `storage/` holds the uploads, the crash report and a SQLite
# database: mount a volume on /app/storage to keep them. Secrets come from environment
# variables.
FROM scratch AS prod
COPY --from=build /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/
COPY --from=build /image/tmp /tmp
COPY --from=build --chown=65532:65532 /image/storage /app/storage
COPY --from=build /{{name}} /app/{{name}}
WORKDIR /app
USER 65532:65532
ENTRYPOINT ["/app/{{name}}"]
