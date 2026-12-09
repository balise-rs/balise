//! `DEP`: the project's dependencies, and what protects it from a compromised one.

codes! {
    DEP0001 {
        title: "A version too recent to install",
        message: "pnpm refused {packages}: published within the release age of `frontend/pnpm-workspace.yaml`",
        fix: "Wait until they are old enough, or pick an older version in `frontend/package.json`. When the lockfile holds them, resolve it again under the release age: `pnpm clean --lockfile` in `frontend/`, then `balise dev` installs again. Never lower `minimumReleaseAge` or exclude a package to get it sooner.",
        explanation: r#"
A version of an npm package is installed only once it has been published for 7 days
(`minimumReleaseAge` in `frontend/pnpm-workspace.yaml`, in minutes): most malicious
releases are found and removed within that time. pnpm refuses a version asked for in
`package.json` that is younger, and a lockfile that holds one, written without the policy.

Lowering the release age, or listing a package in `minimumReleaseAgeExclude`, takes that
protection away: it is the user's decision, which `balise check` reports (`DEP0004`).
"#,
    }
    DEP0002 {
        title: "A version published with fewer guarantees",
        message: "pnpm refused {packages}: published with fewer guarantees than the version before (trust downgrade)",
        fix: "Keep the version before in `frontend/package.json`, and tell the user: a release without the provenance or the signature of the ones before can be a compromised one. Check the package's repository before trusting it.",
        explanation: r#"
`trustPolicy: no-downgrade` in `frontend/pnpm-workspace.yaml` refuses a version that has
less evidence of where it comes from than earlier ones: published without provenance when
the versions before had it, or by another account. A stolen token publishes that way.

Listing a package in `trustPolicyExclude`, or removing the policy, is the user's decision,
which `balise check` reports (`DEP0004`).
"#,
    }
    DEP0003 {
        title: "Install script refused by pnpm",
        message: "pnpm refused to install: {packages} run a script when installed, which `allowBuilds` does not allow",
        fix: "Use a package that needs no script, if one does the same. If this one needs it (a native module to build), allowing it is the user's decision: tell them; they add it under `allowBuilds` in `frontend/pnpm-workspace.yaml`, with `true`.",
        explanation: r#"
An install script runs with the rights of whoever installs: it is how compromised packages
steal tokens and keys. No package of the project runs one, unless `allowBuilds` in
`frontend/pnpm-workspace.yaml` lists it with `true`; pnpm refuses to install until each
one is allowed or denied (`false`, installed without its script).

Most packages that ship a native binary need no script: pnpm installs the binary for the
machine from their optional dependencies.
"#,
    }
    DEP0004 {
        title: "A protection of the dependencies lowered",
        message: "`frontend/pnpm-workspace.yaml` {what}",
        fix: "It takes away a protection from compromised packages: only the user decides it. Once they did, write why on its line or the line above: `# balise:allow DEP0004 <reason>`; otherwise, put it back: {restore}.",
        explanation: r#"
`balise new` writes `frontend/pnpm-workspace.yaml` with what protects the project from a
compromised npm package: a release age of 7 days (`minimumReleaseAge: 10080`), no trust
downgrade (`trustPolicy: no-downgrade`), and no install script (`allowBuilds: {}`).
`balise check` reports each setting that lowers them, and each package excluded from them,
until its line says why it was decided. The reason stays in the file, where the diff shows
it.
"#,
    }
    DEP0005 {
        title: "No such package",
        message: "`{name}` is not a package of {registry}",
        fix: "Check its name at {site}. A package name guessed may be one a malicious package waits under: add only a package whose page you checked.",
        explanation: r#"
`balise add` looks a package up in its registry, npm or crates.io, before adding it. A name
that does not exist is often a guess; attackers publish packages under the names agents
guess, so the guess must be checked, never retried with a close name.
"#,
    }
    DEP0006 {
        title: "No version old enough",
        message: "No version of `{name}`{asked} is 7 days old yet",
        fix: "Wait until one is ({newest} was published {age}), or ask for an older version: `balise add {ecosystem} {name}@<version>`.",
        explanation: r#"
`balise add` adds the newest version published for 7 days at least, not a pre-release and
not withdrawn: most malicious releases are found and removed within a week. A version
asked for that is younger is refused, as pnpm refuses it (`DEP0001`).
"#,
    }
    DEP0007 {
        title: "A name close to a popular package",
        message: "`{name}` is close to `{popular}`, one of the most used {kind}",
        fix: "If you meant `{popular}`: `balise add {ecosystem} {popular}`. If `{name}` is the one wanted, checked on its page: `balise add {ecosystem} {name} --exact-name`.",
        explanation: r#"
Malicious packages are published under names one letter away from popular ones
(typosquatting), waiting for a typo or a guess. `balise add` compares the name with those
of the most downloaded npm packages and crates, and refuses a close one until it is
confirmed with `--exact-name`.
"#,
    }
    DEP0008 {
        title: "A version with known advisories",
        message: "`{name}@{version}` has known advisories: {advisories}",
        fix: "Ask for a version they do not affect, `balise add {ecosystem} {name}@<version>`: each advisory says where it is fixed, at https://osv.dev/vulnerability/<id>.",
        explanation: r#"
`balise add` asks osv.dev, which gathers the advisories of npm, crates.io and GitHub,
whether the version to add has known vulnerabilities, and refuses it when it does. The
packages that come with it are asked after, and said.
"#,
    }
    DEP0009 {
        title: "A package to add runs a script when installed",
        message: "`{name}@{version}` runs a script when installed ({scripts})",
        fix: "Use a package that needs no script, if one does the same. If this one needs it, allowing it is the user's decision: tell them; they add `{name}: true` under `allowBuilds` in `frontend/pnpm-workspace.yaml`, then `balise add` adds it.",
        explanation: r#"
An install script runs with the rights of whoever installs: it is how compromised packages
steal tokens and keys. pnpm runs none unless `allowBuilds` lists the package (`DEP0003`);
`balise add` says so before adding it.
"#,
    }
    DEP0010 {
        title: "A registry that does not answer",
        message: "`balise add` cannot reach {what}: {cause}",
        fix: "Check the network, and that curl is installed (`curl --version`): `balise add` adds nothing it could not check.",
        explanation: r#"
`balise add` reads the registry (npm or crates.io) and osv.dev with curl, on this machine,
before anything is installed. Without an answer, nothing is checked, so nothing is added.
"#,
    }
    DEP0011 {
        title: "Nothing to install with",
        message: "`balise add {ecosystem}` needs {tool} or Docker, and neither is installed",
        fix: "Install Docker (https://docs.docker.com/get-docker/) to install in the dev container, or {tool} on this machine ({url}).",
        explanation: r#"
`balise add` installs in the dev container when Docker is installed, away from this
machine's credentials, and with this machine's pnpm or cargo with `--native`, or without
Docker. Balise never installs pnpm on this machine.
"#,
    }
    DEP0012 {
        title: "A dependency that could not be added",
        message: "`{command}` failed: {cause}",
        fix: "Read what it says: a version its other dependencies do not accept, no network. Nothing was changed: `package.json`, `Cargo.toml` and their lockfiles are as they were.",
        explanation: r#"
`balise add` adds the version it checked with pnpm or cargo. When they fail for another
reason than a protection of the project (`DEP0001` to `DEP0003`), the files they changed
are put back, and what they said is the cause.
"#,
    }
    DEP0013 {
        title: "A package that came with the one added is too recent",
        message: "pnpm refused {packages}, which come with `{name}@{version}`: published within the release age of `frontend/pnpm-workspace.yaml`",
        fix: "`{name}@{version}` is old enough, but what it depends on is not: add an older version of it, whose dependencies are old enough (`balise add npm {name}@<older version>`), or wait until they are. Nothing was changed. Never lower `minimumReleaseAge` or exclude a package to get it sooner.",
        explanation: r#"
pnpm applies the release age (`minimumReleaseAge` in `frontend/pnpm-workspace.yaml`) to
every package an install brings, not only to the one asked for. `balise add` picks a
version of the package that is old enough, but a package it depends on can be younger,
with no older version its range accepts. The packages named are those, not the one added:
there is nothing to change in `frontend/package.json` for them.

Lowering the release age, or listing a package in `minimumReleaseAgeExclude`, takes the
protection away: it is the user's decision, which `balise check` reports (`DEP0004`).
"#,
    }
}
