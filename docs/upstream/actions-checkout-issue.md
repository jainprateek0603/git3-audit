# DRAFT (not filed): review, then file manually.

> Before filing:
>
> 1. Reproduce once with a Git built with `WITH_BREAKING_CHANGES=YesPlease` (git-next image, plan M0).
> 2. Re-check that no issue or PR covers it (search "object-format", "Git 3.0", "sha1").
> 3. Confirm the latest release still has the same `init()` code (true for v7.0.1 and `main` on 2026-12-08).

**Repo:** `actions/checkout`
**Title:** Checkout of SHA-1 repositories fails when the runner's Git defaults to SHA-256 (Git 3.0)

### Summary

Git 3.0 changes the default object format for **new** repositories from SHA-1 to SHA-256 (`Documentation/BreakingChanges.adoc`; the code is already gated behind `WITH_BREAKING_CHANGES`). The Git 2.98 release notes call 2.98 the antepenultimate release before 3.0, and 3.0 is expected around April 2027 ([LWN](https://lwn.net/Articles/1094575/)).

`git-command-manager.ts` `init()` adds `--object-format=sha256` only when the GitHub API reports a SHA-256 repository (`tryGetRepositoryObjectFormat`, from #2439). SHA-1 repositories, and any API failure, get a plain `git init`. On a runner whose Git defaults to SHA-256, that creates a SHA-256 repository. The following `git fetch` from the SHA-1 remote then fails.

### Reproduction (simulating the 3.0 default with today's Git)

```sh
git init --bare sha1-remote.git                      # stands in for a SHA-1 GitHub repo
git clone sha1-remote.git seed && (cd seed && git commit --allow-empty -m x && git push origin HEAD)
GIT_DEFAULT_HASH=sha256 git init work                # what checkout's init() produces under Git 3.0 defaults
git -C work remote add origin "$PWD/sha1-remote.git"
git -C work fetch origin
# fatal: mismatched algorithms: client sha256; server sha1
```

Observed with Git 2.55.0. It also reproduces with `git init --object-format=sha256`.

### Suggested fix

Always pass the detected format explicitly, so the result does not depend on the runner's default:

- When the API reports `sha1`, run `git init --object-format=sha1`. The flag exists since Git 2.27. checkout already parses the Git version, and older Git defaults to SHA-1 anyway.
- When the format is unknown (API failure, non-GitHub server), default to `sha1`, or ask the remote: `git ls-remote --show-object-format <url>` (Git ≥ 2.98) prints an `object-format: <fmt>` line before the refs.
- `-c init.defaultObjectFormat=sha1` also works: it is read since Git 2.47 and ignored before. But an exported `GIT_DEFAULT_HASH` overrides it, while the flag wins.

### Impact

Every workflow using `actions/checkout` on a runner that ships Git 3.0 (self-hosted runners first, then hosted images), for every SHA-1 repository.
