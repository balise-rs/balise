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
        title: "A package that runs a script when installed",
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
}
