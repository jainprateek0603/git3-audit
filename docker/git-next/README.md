# git-next

Upstream Git built with `WITH_BREAKING_CHANGES=YesPlease`: the Git 3.0 behaviour, compiled in. It is used for premise and fix tests ([premises/](../../premises/)) and for faithful-mode simulate ([architecture §8.3](../../docs/04-architecture.md)).

| | |
|---|---|
| Image | `ghcr.io/jainprateek0603/git-next:<version>`, e.g. `2.98.0-rc1` |
| Git | upstream tag `v2.98.0-rc1`, commit `dbf0ae4b031f87a2770f0f1c1d9c7db24354236f` (the build fails if the tag resolves elsewhere) |
| Base | `debian:trixie-slim`, pinned by digest; Debian `rustc`/`cargo` for Git's Rust parts |
| Binary | `/opt/git-next/bin/git` (also `$GIT_NEXT`). **Not on `PATH`**, so nothing in the image uses it by accident |
| Extras | `curl`, `gcc`, `libc6-dev`: enough for CI to install a Rust toolchain and run `cargo xtask premise` |

The build checks that the 3.0 defaults are really compiled in: a plain `git init` must give `sha256`, `reftable` and branch `main`. Otherwise it fails.

## Use

```sh
docker build -t git-next:2.98.0-rc1 docker/git-next
docker run --rm git-next:2.98.0-rc1 /opt/git-next/bin/git version

# premises + fixes against it (from the repo root)
docker run --rm -v "$PWD:/w" -w /w git-next:2.98.0-rc1 sh -c '
  curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal -q && . "$HOME/.cargo/env" &&
  cargo xtask premise --mode next --strict --all --git /opt/git-next/bin/git'
```

The Action uses the image for `simulate-git: git-next`: it copies `/opt/git-next` out of it and runs that Git on the runner. The binaries need glibc 2.38 or later (Debian 13, Ubuntu 24.04), and `/opt/git-next` must stay the path, because Git looks for its helpers there.

## Tarball

> **Not published yet**, and the release job has never run.

Each run of the workflow also packs `/opt/git-next` as `git-next-<version>-x86_64-unknown-linux-gnu.tar.xz`, for machines without Docker, and keeps it as a workflow artifact together with the source of that Git, the Dockerfile, this file and `SHA256SUMS`. A run by hand on `main` with `release` attests the archives and publishes everything as the pre-release `git-next-<version>`. Never push a tag of that name by hand: `release.yml` would take it for a version of git3-audit. After that:

```sh
gh release download git-next-2.98.0-rc1 --repo jainprateek0603/git3-audit --pattern '*linux-gnu.tar.xz'
gh attestation verify git-next-*-linux-gnu.tar.xz --repo jainprateek0603/git3-audit
sudo tar -C /opt -xJf git-next-*-linux-gnu.tar.xz
```

CI: [`.github/workflows/git-next.yml`](../../.github/workflows/git-next.yml) builds and publishes the image when this folder changes; the `premises-next` job in [`ci.yml`](../../.github/workflows/ci.yml) runs the premises inside it on every push.

## New upstream tag

Change `GIT_TAG` and `GIT_COMMIT` (the peeled commit: `git ls-remote https://github.com/git/git 'refs/tags/<tag>^{}'`) in both stages of the Dockerfile, and the image tag in `ci.yml`. The workflow derives the image version from `GIT_TAG`. When the image is published, copy its digest from the summary of the job to `GIT_NEXT_IMAGE` in [`action/lib.sh`](../../action/lib.sh).

Each publish of the same version gives a new digest and leaves the old one without a tag. Do not delete such versions from the registry: released versions of the Action name them.

## Licence and source offer (threat T14)

The image and the tarball contain Git, which is licensed under the **GNU General Public License, version 2** (`/opt/git-next/share/doc/git-next/COPYING`). It is a separate artifact from git3-audit, which stays MIT OR Apache-2.0 and neither contains nor links Git.

The binaries are built unmodified from upstream source:

- Source: <https://github.com/git/git>, tag `v2.98.0-rc1`, commit `dbf0ae4b031f87a2770f0f1c1d9c7db24354236f` ([tarball](https://github.com/git/git/archive/dbf0ae4b031f87a2770f0f1c1d9c7db24354236f.tar.gz)).
- Build recipe: this Dockerfile (`make prefix=/opt/git-next WITH_BREAKING_CHANGES=YesPlease NO_GETTEXT=YesPlease NO_TCLTK=YesPlease NO_PERL=YesPlease NO_PYTHON=YesPlease all install`). No patches.
- The same facts are in the image and the tarball at `/opt/git-next/share/doc/git-next/SOURCE` and in its OCI labels.

For three years from the date an image or a tarball is published, the project will also provide the complete corresponding source for it on request: open an issue on this repository. Debian packages in the base image come with their own source offers from Debian.
