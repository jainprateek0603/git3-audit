# Dogfood report: 20 public repositories

Run on 2026-12-22 for milestone M2. It checks false positives, misses and speed on real code before v0.1.0.

**Method.** Shallow clones of 20 repositories, chosen to differ in language, size and use of Git, plus this repository. They were only read by the scanner: none of their code was run or built. Each was scanned with a release build, without config files and inline ignores, at the default confidence (medium). Every error was read in its source, and so was a sample of the warnings. "Before" is commit `fd2ae4f`; "after" is the commit that adds this page.

## Result

- Errors went from 133 to 77, warnings from 208 to 203.
- No known false positive is left at error level. Three errors in ohmyzsh are correct but harmless (see [Limits](#known-limits)).
- 12 errors are new: the scanner missed them before (ohmyzsh 5, brew 3, git 3, nvm 1).
- This repository: 0 findings, 66 suppressed. All are test inputs, rule examples and premise scripts, listed with reasons in [`.git3-audit.toml`](../.git3-audit.toml).

| Repository | Commit | Files | Scanned | Before (errors / warnings) | After |
|---|---|---|---|---|---|
| gitpython-developers/GitPython | `69aaa75b65d1c1eecdd435398ba5c646b0a504bd` | 413 | 258 | 14 / 3 | 12 / 4 |
| GitTools/GitVersion | `47b7e1fb44900baa39b132d20deb3265f9c17bf7` | 1,399 | 977 | 0 / 0 | 0 / 0 |
| peaceiris/actions-gh-pages | `b9fa2717ebe8607b70f4407b3286c90b4983a6a1` | 88 | 41 | 0 / 0 | 0 / 0 |
| Homebrew/brew | `a0c65db78a9a8fdb84afa16e505c76196969d644` | 3,759 | 2,818 | 6 / 14 | 9 / 14 |
| rust-lang/cargo | `05ed604f24df8f0c1965e94fb53dc3522869612b` | 3,110 | 1,418 | 0 / 0 | 0 / 0 |
| actions/checkout | `f548e57e544e1ff5a4c46bf1e1b8685f8e4a348a` | 101 | 85 | 0 / 2 | 0 / 2 |
| desktop/dugite | `6161d8253f0b1dca778d8d8d3900195e81b7403f` | 59 | 35 | 0 / 1 | 0 / 1 |
| devcontainers/features | `0eba3ba986dfe43c13cf9adb780f8c9d74055bae` | 669 | 532 | 0 / 1 | 0 / 1 |
| git/git | `dec13ab65fd1479d0d70a320aeac692fd289dcf2` | 4,881 | 2,430 | 40 / 19 | 9 / 38 |
| git-lfs/git-lfs | `70ab27b7190ed1ff46675cee08bcac90390f5072` | 661 | 430 | 42 / 5 | 15 / 25 |
| jenkinsci/git-plugin | `9251ae30a5b0ef9b9c23aaeb2ec042b4e1d4a33c` | 741 | 340 | 21 / 8 | 21 / 4 |
| gitlab-org/gitlab-runner | `3320c875bc4934191247bab49f19e3199e4301fc` | 1,516 | 1,156 | 1 / 2 | 0 / 3 |
| go-git/go-git | `fbc7276a924ced83560e1fbfea964c282b87372e` | 813 | 790 | 4 / 97 | 0 / 57 |
| kubernetes/kubernetes | `b4bf45903d15ec3188ebaf3a3081c33fc6594401` | 32,122 | 25,575 | 0 / 0 | 0 / 0 |
| libgit2/libgit2 | `7d179f79d6aeb2bbde6177151aec5dbf4636a130` | 15,632 | 1,308 | 3 / 56 | 3 / 52 |
| nvm-sh/nvm | `bf07ca57ce61b1b82aefeb0fa3c64d36c2eb9c7e` | 693 | 569 | 0 / 0 | 1 / 0 |
| ohmyzsh/ohmyzsh | `85eb471f60886ff4344dc7ede65b247640ccb287` | 1,235 | 464 | 1 / 0 | 6 / 2 |
| pre-commit/pre-commit | `e2d26b6868e6eeb7cced42d72e49efb5530876d4` | 203 | 182 | 0 / 0 | 0 / 0 |
| actions/runner-images | `068ac4185870a35129448920707e47f677818699` | 538 | 452 | 1 / 0 | 1 / 0 |
| semantic-release/semantic-release | `01b51b878730def2688c59405bf9946ed402c6b3` | 46 | 34 | 0 / 0 | 0 / 0 |

| Rule | Before (errors / warnings) | After |
|---|---|---|
| G3101 | 10 / 0 | 7 / 1 |
| G3102 | 12 / 0 | 11 / 0 |
| G3103 | 1 / 0 | 2 / 0 |
| G3104 | 1 / 0 | 0 / 0 |
| G3105 | 0 / 0 | 4 / 0 |
| G3201 | 0 / 20 | 0 / 20 |
| G3202 | 0 / 3 | 0 / 3 |
| G3203 | 43 / 183 | 5 / 173 |
| G3301 | 25 / 0 | 25 / 0 |
| G3405 | 0 / 0 | 0 / 4 |
| G3501 | 0 / 2 | 0 / 2 |
| G3601 | 26 / 0 | 16 / 0 |
| G3701 | 13 / 0 | 7 / 0 |
| G3702 | 2 / 0 | 0 / 0 |
| **Total** | 133 / 208 | 77 / 203 |

## False positives fixed

| Where | What was wrong | Fix |
|---|---|---|
| git `t/` (G3601, G3701, G3702) | Tests source `test-lib.sh`, which sets `safe.bareRepository` and `GIT_DEFAULT_HASH` | Settings are followed into files of the tree that a shell script sources |
| git-lfs (G3701, 7) | The server repository is made by a sourced helper | Same; the remote then counts as local |
| git `lib-submodule-update.sh` (G3701) | `submodule add` was not seen as a clone | It is now |
| git `t1409` (G3101, G3102) | Test needs the `REFFILES` prerequisite | `REFFILES`, or `--ref-format=files` on every `init`, silences G3101–G3105 |
| go-git (G3101, 4) | Code that also handles reftable | Files that mention reftable get lower confidence |
| gitlab-runner (G3101) | A path is built, its use is not visible | Warning |
| git, git-lfs (G3203) | Null IDs in printed text, here-documents and test titles | Warning, unless a program that uses the value reads them |
| nvm `install.sh:233` (G3301) | `show-ref refs/heads/master` only asks whether an old branch exists | Silent once the repository has fetched |

Reading `.git/remotes` or `.git/branches` (G3405) is now a warning, because an absent directory is normal there. Writing stays an error.

## Misses fixed

- **ohmyzsh `oh-my-zsh.sh`** (3 errors). The zsh-only expansion `"${${(%):-%x}:a:h}"` on line 51 made the bash parser read the next 140 lines as one string. When a parse has errors, zsh-only expansions are now masked at the same length and the text is parsed again.
- **nvm `install.sh:222`** (G3701). `--git-dir="$DIR/.git"` stopped the parsing of global options.
- **git `l10n.yml`** (G3701). The repository that fetches was bare itself and was taken for the server.
- **brew `release.yml:167`** (G3701). `git -C "$dir"` was not matched to `git init "$dir"`.
- **git-prompt, git-completion, brew `utils/git.sh`** (G3101, G3105, G3405). `$__git_repo_path` and similar variable names are now known to hold the Git directory, and so is any `$x` in `$x/packed-refs` or `$x/CHERRY_PICK_HEAD`.
- **G3501 on `ubuntu-slim`**. In `actions/runner-images`, 16 of 17 image pages list Rust. `ubuntu-slim` does not, so Git source builds there are reported.

## Speed

Intel Core i5-13450HX (10 cores, 16 threads), Windows 11, release build, nothing else running, files read once before. Medians.

| Tree | Files | Scanned | 16 threads | 8 threads |
|---|---|---|---|---|
| libgit2 | 10,529 | 1,308 | 0.37 s | 0.34 s |
| kubernetes `staging/` | 17,209 | 14,183 | not measured | 0.70 s |
| kubernetes | 32,116 | 25,575 | 1.2 s | 1.5 s |

- The target (10k files in under 1 s on 8 cores) is met for files that were read before. "8 threads" means 8 of the 16 logical processors, which is less than 8 full cores.
- **The first scan of a fresh clone is much slower on this machine.** One run over kubernetes took 197 s with four scans in parallel. The time is spent opening files, not in the scanner. A program that only reads the same 32,116 files, with no analysis, took 72.7 s the first time and 0.6 s the second. The walk took 0.5 s and 0.2 s. For libgit2 the reads took 7.6 s, then 0.16 s.
- The cause of the slow first read was not isolated. Windows Defender real-time protection was on and its process was busy, and the disk cache was cold. No system setting was changed to test this. Linux and CI runners were not measured.
- Following sourced files and the second parse add no measurable time: kubernetes 1.19 s before and 1.21 s after, git 0.26 s and 0.28 s, with run-to-run spread larger than the difference.

## Known limits

- **Fallbacks are not understood.** `oh-my-zsh.sh` 160, 189 and 190 read `HEAD` and `packed-refs` directly. The statements are right for Git 3.0, but the script rejects the `.invalid` branch name and falls back to `git rev-parse`, so it keeps working.
- G3301 reports each use of `master`, not each `git init`: two git-plugin scripts give 21 errors.
- Variable names outside the known list are not taken for a Git directory (brew: `$git_directory/HEAD`).
- Quoted test bodies (`test_expect_success '…'`) are not parsed as shell.
- Git calls through a project's own wrapper are not seen in code (pre-commit: `_git_cmd('fetch', …)`).
- Some findings look right but have low confidence, so they are hidden by default: ohmyzsh `branch.plugin.zsh:11` and `github.plugin.zsh:48`, actions-gh-pages `git-utils.ts:226`, GitPython `test_repo.py:1261` (an error before; the file mentions reftable elsewhere).
- Warnings were sampled, not all read.

## PowerShell and Makefiles (2026-12-23)

The same 20 repositories, plus 12 with many `.ps1` files or Makefiles: PowerShell, PowerShell-Docs-DSC, Scoop, posh-git, arcade, choco, vcpkg-tool, azure-sdk-tools, build-extra, openwrt, moby and redis. Compared with the build before the change:

| | Errors | Warnings |
|---|---|---|
| Before | 85 | 231 |
| After | 90 | 237 |

- No finding was lost and no fingerprint changed.
- All 5 new errors were read in their source, and none is a known false positive:
  - posh-git `src/GitUtils.ps1` reads `HEAD`, `CHERRY_PICK_HEAD` and `REVERT_HEAD` as files (3 errors).
  - PowerShell `Start-CodeCoverageRun.ps1` and azure-sdk-tools `pr-matrix-generation-acceptance.helpers.ps1` fetch from GitHub into a fresh `git init` (G3701).
- The 6 new warnings are SHA-1-only patterns in `-match`, `-cnotmatch` and `ValidatePattern` (G3201).
- The Makefiles (over 1,100) gave no new finding. A search for the known patterns in them found one miss: go-git's `Makefile` builds Git from a URL that is in a make variable (G3501).
- Of about 9,750 recipe lines, 84 are not fully parsed (mostly calls to `make` functions that span lines). They are searched as plain text.

Speed, best of 6 runs on files read before, with other programs running (so slower than the table above): PowerShell 0.32 s before and 0.34 s after, azure-sdk-tools 0.62 s and 0.71 s, moby 2.17 s and 2.21 s, kubernetes 4.81 s and 4.92 s, git 0.81 s and 0.78 s. openwrt went from 0.54 s to 0.76 s, because its 985 Makefiles are now read.

## Rules that are off or notes by default (2026-12-23)

G3204 to G3207, G3602 and G3801 turned on in a config file, on the same 32 clones (the 20 above and the 12 of the PowerShell run). "Shown" is the default confidence (medium); "low" needs `--min-confidence low`. All findings of G3204 to G3207 were read in their source. For G3602 and G3801, samples were read.

| Rule | Shown | Right | Low | Where | Recommended default |
|---|---|---|---|---|---|
| G3204 | 9 | 9 | 0 | GitPython | off; warning if the M5 corpus confirms it |
| G3205 | 0 | – | 12, all wrong | kubernetes 4, redis 5, libgit2, moby, openwrt | off |
| G3206 | 3 | 3 | 0 | go-git | off: too few to judge |
| G3207 | 1 | 1 | 0 | GitVersion | off: too few to judge |
| G3602 | 35 | all in the sample | 143 | libgit2 34, git-lfs 1 | note |
| G3801 | 183 | all in the sample | 0 | 29 of 32 repositories | off |

- **These numbers are small and partly tuned.** The rules were changed after a first run on the same clones, so the result is better than on unseen code. No default was changed.
- **G3204.** `gitdb/util.py:221` treats every ID that is not 40 digits as binary, a real bug with SHA-256. The other 8 are test assertions, which fail once the test repository uses SHA-256.
- **G3205.** No column or buffer for an object ID was found, so nothing is known about real hits. The 12 low ones are other digests of 20 bytes (`unsigned char hash[20]`).
- **G3206.** Three tests build a loose object path with `incomingHash[2:40]`. They use a fixed SHA-1 ID, so they keep working until somebody changes it.
- **G3207.** `GitStatusCalculator.cs:352` hashes a blob with `SHA1.HashData` to compare it with the index. In a SHA-256 repository every file looks changed.
- **G3602.** All are test fixtures stored as bare repositories. The 143 low ones are renamed `.git` folders (`.gitted`) or say `bare = false`.
- **G3801.** Every workflow that uses `actions/checkout` gets one note, and the step can only be fixed by a new release of the action or an environment variable. That is too much text for a default scan.

First run and what changed because of it:

| Rule | Wrong in the first run | Change |
|---|---|---|
| G3205 | `new string('0', 40)` next to `commitId:`; parameters of SHA-1 code (`SHA1_CTX *ctx`); certificate and script digests | The string argument must name an ID; in C only the array's own name counts; 20 bytes under `hash` or `sha1` have low confidence |
| G3207 | 11 test inputs in go-git such as `"blob 5\x00hello"` next to `format.SHA1` | A SHA-1 computation is needed, not only the name |
| G3204 | 7 misses: `hexsha`, `assertEqual(len(x), 40)` | Both are known now |

A text search for `40`, `[20]` and object headers in the first 20 repositories found one more miss: go-git keeps the 40 in a constant (`const hashLen = 40`).

A default scan of the first 20 repositories, compared with the build before: 35 new notes (G3602), no new error or warning, nothing lost, no fingerprint changed.
