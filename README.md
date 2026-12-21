# git3-audit

Find the assumptions in your scripts, CI, hooks and Dockerfiles that Git 3.0 breaks (SHA-256, reftable, `main`, `safe.bareRepository`, removed commands), with fixes that work on the Git versions you support.

**Status: pre-alpha.** No release yet; 12 of the 20 rules planned for v0.1 work. To try it from a checkout:

```sh
cargo run --release -- scan path/to/repo
```

The scan is offline and never runs git or any code from the repository.

Design, plan and rules: [docs/README.md](docs/README.md).

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.
