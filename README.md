# git3-audit

Find the assumptions in your scripts, CI, hooks and Dockerfiles that Git 3.0 breaks (SHA-256, reftable, `main`, `safe.bareRepository`, removed commands), with fixes that work on the Git versions you support.

**Status: pre-alpha.** No release yet; all 20 rules planned for v0.1 work. To try it from a checkout:

```sh
cargo run --release -- scan path/to/repo
```

The scan is offline and never runs git or any code from the repository. It exits 1 when it finds errors (`--fail-on` changes the level).

```sh
git3-audit scan --min-git 2.40 .   # oldest Git the suggested fixes must work on (default 2.25)
git3-audit scan --report json .    # JSON instead of text
git3-audit rules                   # list all rules
git3-audit explain G3701           # why it breaks, fixes, examples, how to ignore it
```

The report ends with what was and was not read. No findings does not prove that a repository is ready for Git 3.0.

All rules: [docs/rules](docs/rules/README.md).

Design, plan and rules: [docs/README.md](docs/README.md).

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.
