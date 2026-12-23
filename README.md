# git3-audit

Find the assumptions in your scripts, CI, hooks and Dockerfiles that Git 3.0 breaks (SHA-256, reftable, `main`, `safe.bareRepository`, removed commands), with fixes that work on the Git versions you support.

**Status: pre-alpha.** No release yet; all 20 rules planned for v0.1 and the 6 added for v0.2 work.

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
git3-audit scan --report human --report gitlab=gl-code-quality.json .   # text, plus a GitLab Code Quality report
git3-audit baseline                # accept the current findings, see below
git3-audit rules                   # list all rules
git3-audit explain G3701           # why it breaks, fixes, examples, how to ignore it
git3-audit simulate -- make test   # run your tests with the defaults of Git 3.0, see below
```

It reads shell scripts, PowerShell scripts, Makefiles, Dockerfiles, Git config files, GitHub Actions, GitLab CI and other CI YAML, and strings and Git calls in source code. In `.cmd` and `.bat` files only plain Git calls are found.

The report ends with what was and was not read. No findings does not prove that a repository is ready for Git 3.0.

SARIF paths start at the repository root, also when you scan a folder of it. GitHub code scanning takes at most 25,000 results and 10 MB (gzip) per upload; above that, the least severe results are dropped, and stderr and the file say how many. Ignored findings are left out because GitHub would open alerts for them; `--sarif-suppressed` adds them for other viewers. `--sarif-category` keeps several uploads for one commit apart.

Upload the file with the `github/codeql-action/upload-sarif` action. It adds the fingerprint GitHub uses to recognise an alert again; an upload through the REST API does not, so alerts can appear twice there.

`--report github` prints the text report, then annotations for the 10 most severe findings of each level (GitHub keeps no more per step), and adds a table of the findings to the step summary. It needs no permissions. Text from the scanned files cannot run workflow commands or add markup. Outside GitHub Actions it prints the same and writes no summary.

### Only new findings

```sh
git3-audit baseline .                                    # writes ./.git3-audit-baseline.json
git3-audit scan --baseline .git3-audit-baseline.json .   # hides these, reports and fails on new ones
```

Commit the file. Findings are recognised again when their lines move, but not when the line itself or the file name changes. Use the same folder and the same `--min-confidence` for both commands. The scan says how many entries no longer match a finding. Run `baseline` again to drop them; this also accepts all new findings, and it prints how many it added and removed. The file is only read when you name it with `--baseline`.

### Only some files

`--files-from FILE` scans only the files in a list; `-` reads it from stdin:

```sh
git diff --name-only -z origin/main... | git3-audit scan --files-from - .
```

One path per line, or separated by NUL. Paths are relative to the scanned folder (for a subfolder use `git diff --relative`) or absolute; `\` works on Windows. Deleted files are skipped and counted. Paths outside the scanned folder are never read, and ignore files such as `.gitignore` still apply.

### Check the ignores

`--report-unused-ignores` warns about ignore comments and `[[ignore]]` entries in `.git3-audit.toml` that match no finding. It does not change the exit code. `--deny-blanket-ignores` exits 1 when an ignore comment names no rule, whatever `--fail-on` says.

### Run your tests with Git 3.0 defaults

The scan finds known patterns. `simulate` runs a command, such as your test suite, with the new defaults switched on in the Git you have:

```sh
git3-audit simulate -- make test
git3-audit simulate --only sha256,reftable -- ./ci/test.sh   # or --without bare
```

| Name | Default of Git 3.0 | Exact with | Approximate with |
|---|---|---|---|
| `sha256` | new repositories use SHA-256 | Git 2.47 | Git 2.27 |
| `reftable` | new repositories store refs as reftable | Git 2.47 | Git 2.45 |
| `main` | the first branch is `main` | Git 2.32 | |
| `bare` | bare repositories need `--git-dir` | Git 2.38 | |

**It runs your command, so use it only for code you trust.** It does not change your Git config: the defaults are in a temporary file that ranks below every other setting. Flags, environment variables, `git -c` and your repository, global and system config still win, as they will with Git 3.0. If one of these settings hides a new default, the output names it. *Approximate* means set through an environment variable, which also overrides `git -c` and config files, so a script that is already fixed that way can still fail.

Before the command starts, the tool checks each default in a scratch repository. If one did not take effect, it does not run the command. It prints what is simulated and what is not on stderr; stdout belongs to your command.

Not simulated are the commands and files that Git 3.0 removes, such as `git whatchanged`. Git calls that do not get the environment are not simulated either: `env -i`, `sudo`, containers, WSL, `ssh`, or a test suite that sets `GIT_CONFIG_NOSYSTEM`. For the removals and for test suites that clear the environment but keep `PATH`, use a Git that is built with `WITH_BREAKING_CHANGES`, for example from [docker/git-next](docker/git-next/README.md):

```sh
git3-audit simulate --git /opt/git-next/bin/git -- make test
```

This puts that Git first on `PATH` and sets nothing else. A warning tells you when it does not have the 3.0 defaults.

The exit status is that of your command (128 + number when a signal ended it). It is 125 when `simulate` itself fails, 126 when the command cannot be executed and 127 when it is not found. The command is not passed through a shell; for shell syntax use `-- sh -c '…'`. On Windows, commands such as `npm` that are `.cmd` files work; name the interpreter of a script (`-- bash test.sh`).

#### Compare with today

A command that fails with the new defaults may also fail without them. `--compare` runs it first as it is today, then with the defaults of Git 3.0:

```sh
git3-audit simulate --compare -- make test
```

| Today | Git 3.0 defaults | Exit status |
|---|---|---|
| passes | passes | 0 |
| passes | **fails** | 1 |
| fails | fails: this says nothing about Git 3.0 | 2 |
| fails | passes | 3 |

The statuses 125, 126 and 127 mean the same as above, and 128 + number means that a signal such as Ctrl-C stopped the comparison. The statuses of your command are in the result on stderr. **The command runs twice**, and the second run finds the files the first one left behind, so it must clean up or not depend on them. Input from a pipe or a file is not passed on. `--compare` also works with `--only`, `--without` and `--git`; to find the default that breaks your command, repeat it with `--only`. When both runs have the same defaults, for example because your Git config sets all of them, a warning says so.

#### Set the environment yourself

`--print-env` prints the environment instead of running a command, for a shell session or for the steps of a workflow:

```sh
env=$(git3-audit simulate --print-env sh) && eval "$env"
```

```powershell
git3-audit simulate --print-env pwsh | Out-String | Invoke-Expression
```

```yaml
      - run: git3-audit simulate --print-env github >> "$GITHUB_ENV"
        shell: bash   # also on Windows runners
```

In a workflow it applies to all later steps of the job, except container actions. `--only` and `--without` work here too. The checks are the same as before a run; when one fails, nothing is printed and the status is 125.

The settings are in a new file, in the temporary directory or for `github` in `$RUNNER_TEMP`, which stays after the tool has ended. **To undo it**, run the commands that the tool prints on stderr. They remove the variables (or restore a value you had set) and delete the directory of the file, for example:

```sh
unset GIT_CONFIG_SYSTEM; rm -r '/tmp/git3-audit-env-Ab12Cd'
```

```powershell
Remove-Item Env:GIT_CONFIG_SYSTEM; Remove-Item -Recurse -LiteralPath ('C:\Temp\git3-audit-env-Ab12Cd')
```

Closing the shell also ends the simulation, but leaves the file. If you delete the file and keep the variable, Git silently runs without the new defaults and without the system config of your machine. In a workflow the runner deletes the file after the job; to leave the simulation in one step, start its script with `unset GIT_CONFIG_SYSTEM`. On an older Git, `GIT_DEFAULT_HASH` and `GIT_DEFAULT_REF_FORMAT` can be among the variables. While `GIT_CONFIG_SYSTEM` is set, `git config --system` reads and writes that file, not the one of your machine.

### GitHub Action

> **Not released yet.** The action downloads a release, so it starts working with v0.1.0.

```yaml
name: git3-audit
on: [push, pull_request]
permissions:
  contents: read
jobs:
  git3-audit:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v7
      - uses: jainprateek0603/git3-audit@v0.1.0 # better: the commit SHA of the release
```

It shows findings as annotations and in the step summary, and fails on errors. It runs on Linux, macOS and Windows runners (x64 and ARM64).

Before the scan it checks the SHA-256 checksum of the download and, with `gh attestation verify`, that this repository's release workflow built it from the tag of that version. If one check fails, nothing is unpacked or run and the job fails. No input turns this off. Each version of the action downloads the git3-audit version it belongs to, so pinning the action by SHA pins the tool too. Self-hosted runners need `bash`, `curl` and a recent GitHub CLI (`gh`), and `xz` on Linux and macOS.

| Input | Default | |
|---|---|---|
| `path` | `.` | folder to scan |
| `fail-on` | `error` | `error`, `warning`, `note` or `never` |
| `min-git`, `min-confidence` | from the config | as on the command line |
| `config`, `baseline`, `files-from` | none | as on the command line, relative to the workspace |
| `sarif` | `false` | upload to GitHub code scanning |
| `sarif-category` | `git3-audit` | give each upload for one commit its own |
| `config-from-base` | `false` | in a pull request or merge queue, read the config and the baseline from the base commit |
| `inline-ignores` | `true` | `false` ignores the ignore comments |
| `report-unused-ignores`, `deny-blanket-ignores` | `false` | see [Check the ignores](#check-the-ignores) |
| `simulate` | none | command to run with the defaults of Git 3.0, see [below](#simulate-git-30-in-the-action) |
| `simulate-only`, `simulate-without` | all defaults | `sha256`, `reftable`, `main`, `bare`, separated by commas |
| `simulate-compare` | `false` | run the command twice, first as it is today |
| `simulate-git` | none | `git-next`, or the path of a Git with the 3.0 behaviour |
| `version` | that of the action | another release |
| `binary` | none | run this binary; nothing is downloaded or verified |
| `token` | `github.token` | for the attestation check and `config-from-base`; the scan and the simulated command do not get it |

Outputs: `exit-code` (0 or 1), `sarif-file` (always written), `simulate-exit-code`, `simulate-result` (`passed` or `failed`) and `binary`.

**Permissions.** `contents: read` is enough. `sarif: true` also needs `security-events: write`, and a public repository or a GitHub Code Security licence. The token of a pull request from a fork is read-only, so skip the upload there:

```yaml
permissions:
  contents: read
  security-events: write
# …
      - uses: jainprateek0603/git3-audit@v0.1.0
        with:
          sarif: ${{ github.event_name != 'pull_request' || !github.event.pull_request.head.repo.fork }}
```

**Changes you do not trust.** A pull request can hide its own findings with an ignore comment, or by changing the config or the baseline. `config-from-base: true` with `inline-ignores: false` prevents both. A config or baseline that the base commit does not have is then not used at all. The workflow file itself still comes from the pull request.

#### Simulate Git 3.0 in the Action

`simulate` runs a command after the scan, as [`git3-audit simulate`](#run-your-tests-with-git-30-defaults) does:

```yaml
on: [push, pull_request]   # not pull_request_target
# …
      - uses: actions/checkout@v7
        with:
          persist-credentials: false
      - uses: jainprateek0603/git3-audit@v0.1.0
        with:
          simulate: |
            make
            make test
          simulate-compare: true
```

The command is a Bash script, like `run` with `shell: bash`, and starts in the workspace. Its failure fails the job, also when the scan finds nothing, and has its own message. The scan result is reported either way. The step summary shows the command, the result and the defaults that were simulated. With `simulate-compare: true` the command runs twice, so it must clean up after itself. The job then fails when only the run with the new defaults fails, and also when both fail, because that says nothing about Git 3.0.

**It runs your command, so use it only for code you trust.** The action refuses `simulate` for the events `pull_request_target`, `workflow_run` and `issue_comment`, which have access to the secrets of the repository also when the code comes from a fork. The command gets no token: `GITHUB_TOKEN`, `GH_TOKEN` and the variables for OIDC are removed, also when your workflow sets them. Other variables stay, so do not put secrets there. `actions/checkout` keeps its token on disk for later Git calls; `persist-credentials: false` prevents that. What the command writes to `$GITHUB_ENV`, `$GITHUB_PATH`, `$GITHUB_OUTPUT` or `$GITHUB_STEP_SUMMARY` is dropped.

`simulate-git: git-next` also covers the commands that Git 3.0 removes. It takes a preview Git from the image [git-next](docker/git-next/README.md), which is fixed by its digest, and installs it in `/opt/git-next`. This needs Linux x64 with Docker, glibc 2.38 (`ubuntu-24.04` or later) and root or `sudo` without a password, as on GitHub's runners. On other systems, leave the input empty or name a Git you have built.

### GitLab CI

> **Not released yet.** The job downloads a release, so it starts working with v0.1.0.

```yaml
git3-audit:
  image: alpine:3
  variables:
    VERSION: v0.1.0
    NAME: git3-audit-x86_64-unknown-linux-musl
  rules:
    - if: $CI_PIPELINE_SOURCE == "merge_request_event"
    - if: $CI_COMMIT_BRANCH == $CI_DEFAULT_BRANCH   # to compare merge requests with
  before_script:
    - apk add --no-cache curl xz
    - cd /tmp
    - curl -fsSLO "https://github.com/jainprateek0603/git3-audit/releases/download/$VERSION/$NAME.tar.xz"
    - curl -fsSLO "https://github.com/jainprateek0603/git3-audit/releases/download/$VERSION/$NAME.tar.xz.sha256"
    - sha256sum -c "$NAME.tar.xz.sha256"
    - tar -xJf "$NAME.tar.xz"
    - cd "$CI_PROJECT_DIR"
  script:
    - /tmp/$NAME/git3-audit scan --report human --report gitlab=gl-code-quality.json .
  artifacts:
    when: always   # also when findings fail the job
    paths: [gl-code-quality.json]
    reports:
      codequality: gl-code-quality.json
```

The job fails on errors, and the report is uploaded anyway. The checksum finds a damaged download; it does not prove who built the file. For that, run `gh attestation verify` as shown under [Install](#install).

What GitLab shows depends on your tier ([GitLab's documentation](https://docs.gitlab.com/ci/testing/code_quality/), read on 2026-12-23):

| Place | Free | Premium | Ultimate |
|---|---|---|---|
| Merge request reports | yes | yes | yes |
| **Code Quality** tab of a pipeline | no | yes | yes |
| Lines in the **Changes** view of a merge request | no | no | yes |

A merge request lists the findings that its target branch does not have, and those it fixes. For that, the target branch needs a report too, so the first merge request that adds the job shows no comparison. On every tier the job log has the full text report, and the JSON file can be downloaded.

Errors are `major`, warnings `minor` and notes `info`. Paths start at the repository root. Findings that are ignored or in the baseline are left out. Scans of different folders can run in separate jobs: GitLab combines their reports.

### pre-commit

> **Not released yet.** `rev` needs a tag, so this starts working with v0.1.0.

```yaml
repos:
  - repo: https://github.com/jainprateek0603/git3-audit
    rev: v0.1.0
    hooks:
      - id: git3-audit
        # args: [--baseline, .git3-audit-baseline.json]
```

`git3-audit` builds the tool from source the first time (Rust 1.90 or later and a C compiler). `git3-audit-system` runs the `git3-audit` that is already on your `PATH`.

The hook scans the whole repository, not only the changed files: a change can break a file that did not change, and the result is the same as in CI. Files that Git does not track are scanned too, unless they are ignored. Use a baseline to accept the findings you have today.

### Rules that are off by default

`git3-audit rules` shows a default for each rule. Five rules are off: they guess from names such as `commit_sha` (G3204 to G3207) or are advice only (G3801). G3602 reports notes, which never fail the scan. Turn rules on, off or to another level in `.git3-audit.toml` at the root of the scanned folder:

```toml
[rules]
G3204 = "on"                      # at its own level (warning)
G3602 = { severity = "warning" }  # also turns a rule on
G3501 = "off"
```

The end of the report names the rules that did not run. An ignore for a rule that did not run is not reported as unused.

All rules: [docs/rules](docs/rules/README.md).

Design, plan and rules: [docs/README.md](docs/README.md).

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.
