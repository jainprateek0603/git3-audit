# git-next: upstream Git built with WITH_BREAKING_CHANGES=YesPlease (the Git 3.0
# behaviour, compiled in), installed to /opt/git-next. GPL-2.0: see README.md.
#
#   docker build -t git-next:2.98.0-rc1 docker/git-next
#   docker run --rm git-next:2.98.0-rc1 /opt/git-next/bin/git version
#
# /opt/git-next/bin is NOT on PATH, so tools in the image (and actions run in
# it) do not pick it up by accident. Pass it explicitly (`--git`).

ARG DEBIAN=debian:trixie-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0

FROM ${DEBIAN} AS build
# Upstream tag and the commit it must resolve to (checked below).
ARG GIT_TAG=v2.98.0-rc1
ARG GIT_COMMIT=dbf0ae4b031f87a2770f0f1c1d9c7db24354236f
ARG PREFIX=/opt/git-next

RUN apt-get update \
 && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
      build-essential ca-certificates git rustc cargo \
      libcurl4-openssl-dev libexpat1-dev libssl-dev zlib1g-dev \
 && rm -rf /var/lib/apt/lists/*

WORKDIR /src
RUN git -c advice.detachedHead=false clone -q --depth 1 --branch "$GIT_TAG" \
      https://github.com/git/git.git git \
 && test "$(git -C git rev-parse HEAD)" = "$GIT_COMMIT" \
 || { echo "tag $GIT_TAG is not commit $GIT_COMMIT" >&2; exit 1; }

# Rust is on by default since 2.55 and mandatory under WITH_BREAKING_CHANGES.
RUN cd git \
 && make -j"$(nproc)" prefix="$PREFIX" \
      WITH_BREAKING_CHANGES=YesPlease \
      NO_GETTEXT=YesPlease NO_TCLTK=YesPlease NO_PERL=YesPlease NO_PYTHON=YesPlease \
      all install \
 && install -Dm644 COPYING "$PREFIX/share/doc/git-next/COPYING" \
 && printf '%s\n' \
      "Git $GIT_TAG (commit $GIT_COMMIT) from https://github.com/git/git" \
      "Built with: make prefix=$PREFIX WITH_BREAKING_CHANGES=YesPlease NO_GETTEXT=YesPlease NO_TCLTK=YesPlease NO_PERL=YesPlease NO_PYTHON=YesPlease all install" \
      "Recipe: https://github.com/jainprateek0603/git3-audit/tree/main/docker/git-next" \
      "Corresponding source: https://github.com/git/git/archive/$GIT_COMMIT.tar.gz" \
      > "$PREFIX/share/doc/git-next/SOURCE"

# Fail the build if the 3.0 defaults are not compiled in.
RUN g="$PREFIX/bin/git"; export HOME=/tmp GIT_CONFIG_NOSYSTEM=1; \
    "$g" init -q /tmp/t \
 && test "$("$g" -C /tmp/t rev-parse --show-object-format)" = sha256 \
 && test "$("$g" -C /tmp/t rev-parse --show-ref-format)" = reftable \
 && test "$("$g" -C /tmp/t symbolic-ref --short HEAD)" = main \
 && "$g" version --build-options

FROM ${DEBIAN}
ARG GIT_TAG=v2.98.0-rc1
ARG GIT_COMMIT=dbf0ae4b031f87a2770f0f1c1d9c7db24354236f
LABEL org.opencontainers.image.title="git-next" \
      org.opencontainers.image.description="Upstream Git ${GIT_TAG} built with WITH_BREAKING_CHANGES=YesPlease (Git 3.0 behaviour), in /opt/git-next" \
      org.opencontainers.image.source="https://github.com/jainprateek0603/git3-audit" \
      org.opencontainers.image.licenses="GPL-2.0-only" \
      org.opencontainers.image.version="${GIT_TAG}" \
      dev.git3-audit.git.commit="${GIT_COMMIT}"

# Runtime libraries, plus what CI needs to install a Rust toolchain and run
# `cargo xtask premise` (curl, a C linker).
RUN apt-get update \
 && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
      ca-certificates curl gcc libc6-dev \
      libcurl4t64 libexpat1 libssl3t64 zlib1g \
 && rm -rf /var/lib/apt/lists/*

COPY --from=build /opt/git-next /opt/git-next
ENV GIT_NEXT=/opt/git-next/bin/git
RUN "$GIT_NEXT" version
