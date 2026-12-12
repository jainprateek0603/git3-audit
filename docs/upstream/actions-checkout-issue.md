# DRAFT (not filed): review, then file manually.

> Before filing:
>
> 1. ~~Reproduce once with a Git built with `WITH_BREAKING_CHANGES=YesPlease`.~~ **Done 2026-12-11** with the real action (v7.0.1) on git-next 2.98.0-rc1: it fails. See "Observed" below; the CI job `checkout-on-git-next` in `.github/workflows/git-next.yml` re-checks it on every image build.
> 2. Re-check that no issue or PR covers it (search "object-format", "Git 3.0", "sha1").
> 3. Confirm the latest release still has the same `init()` code (true for v7.0.1 and `main` on 2026-12-08).

**Repo:** `actions/checkout`
**Title:** Checkout of SHA-1 repositories fails when the runner's Git defaults to SHA-256 (Git 3.0)

### Summary

Git 3.0 changes the default object format for **new** repositories from SHA-1 to SHA-256 (`Documentation/BreakingChanges.adoc`; the code is already gated behind `WITH_BREAKING_CHANGES`). The Git 2.98 release notes call 2.98 the antepenultimate release before 3.0, and 3.0 is expected around April 2027 ([LWN](https://lwn.net/Articles/1094575/)).

`git-command-manager.ts` `init()` adds `--object-format=sha256` only when the GitHub API reports a SHA-256 repository (`tryGetRepositoryObjectFormat`, from #2439). SHA-1 repositories, and any API failure, get a plain `git init`. On a runner whose Git defaults to SHA-256, that creates a SHA-256 repository. The following `git fetch` from the SHA-1 remote then fails.

### Observed with a Git 3.0 preview build

Git `v2.98.0-rc1` built with `WITH_BREAKING_CHANGES=YesPlease` (3.0 defaults compiled in), on `PATH` of a job container, then `actions/checkout@v7.0.1` (pinned to `3d3c42e5aac5ba805825da76410c181273ba90b1`) on a public SHA-1 repository, default inputs:

```text
[command]/opt/git-next/bin/git init /__w/<repo>/<repo>
hint: Using 'main' as the name for the initial branch since Git 3.0.
...
[command]/opt/git-next/bin/git -c protocol.version=2 fetch --no-tags --prune --no-recurse-submodules --depth=1 origin +bfeab22d2dde60ee23301261ad009cc1afedf5dc:refs/remotes/origin/main
##[error]fatal: couldn't find remote ref bfeab22d2dde60ee23301261ad009cc1afedf5dc
The process '/opt/git-next/bin/git' failed with exit code 128
Waiting 13 seconds before trying again
```

All three attempts fail the same way and the step fails. The "Determining repository object format" group logs nothing, so `init` runs without `--object-format`, and the new repository is SHA-256.

The message differs from a plain `git fetch`: a SHA-256 repository does not parse a 40-hex string as an object ID, so the commit SHA in the refspec is looked up as a ref name. Fetching by ref instead gives the hash error directly:

```text
$ git -c protocol.version=2 fetch --depth=1 origin +refs/heads/main:refs/remotes/origin/main
fatal: mismatched algorithms: client sha256; server sha1
```

With `git init --object-format=sha1` first, the same fetch succeeds. `git ls-remote --show-object-format` against github.com prints `object-format: sha1`.

### Reproduction (simulating the 3.0 default with today's Git)

```sh
git init --bare sha1-remote.git                      # stands in for a SHA-1 GitHub repo
git clone sha1-remote.git seed && (cd seed && git commit --allow-empty -m x && git push origin HEAD)
GIT_DEFAULT_HASH=sha256 git init work                # what checkout's init() produces under Git 3.0 defaults
git -C work remote add origin "$PWD/sha1-remote.git"
git -C work fetch origin
# fatal: mismatched algorithms: client sha256; server sha1
```

Observed with Git 2.55.0, and with git 2.98.0-rc1 built with `WITH_BREAKING_CHANGES=YesPlease` (where a plain `git init work` is enough). It also reproduces with `git init --object-format=sha256`.

### Suggested fix

Always pass the detected format explicitly, so the result does not depend on the runner's default:

- When the API reports `sha1`, run `git init --object-format=sha1`. The flag exists since Git 2.27. checkout already parses the Git version, and older Git defaults to SHA-1 anyway.
- When the format is unknown (API failure, non-GitHub server), default to `sha1`, or ask the remote: `git ls-remote --show-object-format <url>` (Git ≥ 2.98) prints an `object-format: <fmt>` line before the refs.
- `-c init.defaultObjectFormat=sha1` also works: it is read since Git 2.47 and ignored before. But an exported `GIT_DEFAULT_HASH` overrides it, while the flag wins.

### Impact

Every workflow using `actions/checkout` on a runner that ships Git 3.0 (self-hosted runners first, then hosted images), for every SHA-1 repository.
