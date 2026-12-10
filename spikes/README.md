# spikes

Throwaway experiments that decide design questions. Not part of the workspace, not shipped. Each has its own `Cargo.toml` and lockfile.

| Spike | Question | Result |
|---|---|---|
| [sh-ast](sh-ast/) | tree-sitter 0.27 + tree-sitter-bash 0.25 for shell facts? | **Adopt**, with conditions: [docs/spikes/01-tree-sitter-bash.md](../docs/spikes/01-tree-sitter-bash.md) |
| [yaml-events](yaml-events/) | saphyr-parser 0.4 events: exact spans for every scalar style? | **Adopt**, with conditions: [docs/spikes/02-saphyr-yaml.md](../docs/spikes/02-saphyr-yaml.md) |

Run (from `spikes/sh-ast`):

```sh
cargo test --release --target-dir ../../target/spike
cargo run --release --target-dir ../../target/spike -- dump FILE...      # facts per file
cargo run --release --target-dir ../../target/spike -- corpus DIR|@LIST  # error rate, speed
cargo run --release --target-dir ../../target/spike -- bench FILE...     # parse vs lexer, calibrated
cargo run --release --target-dir ../../target/spike -- stress            # pathological inputs
```

Run (from `spikes/yaml-events`):

```sh
cargo test --release --target-dir ../../target/spike
cargo run --release --target-dir ../../target/spike -- dump FILE...         # scalars, key paths, map check
cargo run --release --target-dir ../../target/spike -- corpus DIR|@LIST     # parse + span-map verification
cargo run --release --target-dir ../../target/spike -- stress              # bombs, nesting, huge inputs
```
