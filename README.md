# git3-audit

Find the assumptions in your scripts, CI, hooks and Dockerfiles that Git 3.0 breaks (SHA-256, reftable, `main`, `safe.bareRepository`, removed commands), with fixes that work on the Git versions you support.

**Status: pre-alpha.** No release yet; all 20 rules planned for v0.1 work.

## Install

> **Not released yet.** Only the build from source works today. The other commands start working with v0.1.0.

From source, today (Rust 1.90 or later and a C compiler):

```sh
cargo install --locked --git https://github.com/jainprateek0603/git3-audit git3-audit
```

From v0.1.0 on:

```sh
# crates.io: build from source, or fetch the prebuilt binary
cargo install --locked git3-audit
cargo binstall git3-audit

# Linux and macOS, no Rust needed
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/jainprateek0603/git3-audit/releases/latest/download/git3-audit-installer.sh | sh
```

```powershell
# Windows, no Rust needed
powershell -ExecutionPolicy Bypass -c "irm https://github.com/jainprateek0603/git3-audit/releases/latest/download/git3-audit-installer.ps1 | iex"
```

Prebuilt binaries: Linux x86_64 (glibc and static musl) and aarch64 (glibc), macOS x86_64 and Apple silicon, Windows x86_64. Each archive has a `.sha256` file and a GitHub attestation:

```sh
gh attestation verify git3-audit-x86_64-unknown-linux-gnu.tar.xz --repo jainprateek0603/git3-audit
```

## Use

```sh
git3-audit scan path/to/repo
```

The scan is offline and never runs git or any code from the repository. It exits 1 when it finds errors (`--fail-on` changes the level).

```sh
git3-audit scan --min-git 2.40 .   # oldest Git the suggested fixes must work on (default 2.25)
git3-audit scan --report json .    # JSON instead of text
git3-audit scan --report human --report sarif=git3.sarif .   # text, plus SARIF 2.1.0 for GitHub code scanning
git3-audit scan --report github .  # in GitHub Actions: annotations and a step summary
git3-audit rules                   # list all rules
git3-audit explain G3701           # why it breaks, fixes, examples, how to ignore it
```

The report ends with what was and was not read. No findings does not prove that a repository is ready for Git 3.0.

SARIF paths start at the repository root, also when you scan a folder of it. GitHub code scanning takes at most 25,000 results and 10 MB (gzip) per upload; above that, the least severe results are dropped, and stderr and the file say how many. Ignored findings are left out because GitHub would open alerts for them; `--sarif-suppressed` adds them for other viewers. `--sarif-category` keeps several uploads for one commit apart.

Upload the file with the `github/codeql-action/upload-sarif` action. It adds the fingerprint GitHub uses to recognise an alert again; an upload through the REST API does not, so alerts can appear twice there.

`--report github` prints the text report, then annotations for the 10 most severe findings of each level (GitHub keeps no more per step), and adds a table of the findings to the step summary. It needs no permissions. Text from the scanned files cannot run workflow commands or add markup. Outside GitHub Actions it prints the same and writes no summary.

All rules: [docs/rules](docs/rules/README.md).

Design, plan and rules: [docs/README.md](docs/README.md).

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.
