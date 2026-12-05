# Balise

A Rust web framework designed to be used by AI coding agents.

Balise is a pre-release: its API can still change between versions.

## Install

The `balise` launcher is installed once per machine. It needs Rust and, to run a project, Docker:

    cargo install balise --version '>=0.1.0-alpha'

Without `--version`, cargo skips pre-releases and finds nothing to install.

## Start a project

    balise new shop
    cd shop
    balise dev

`balise new` asks for a database, a front end and the sign-in method, or takes them as flags. `balise dev` runs the app in Docker and reloads it on each change. In a project, `balise explain api` prints the API of the project's version, and `balise check` compiles and explains errors.

## Documentation

- Using Balise: [docs/application.md](docs/application.md) (the API), [docs/web.md](docs/web.md) (the front end and its client)
- What changed between versions: [CHANGELOG.md](CHANGELOG.md)
- Design: [docs/architecture.md](docs/architecture.md)
- [llms.txt](llms.txt): the API, settings, error codes and commands in one file, for a model that reads about Balise outside a project
- Contributing: [AGENTS.md](AGENTS.md)

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT), at your option.
