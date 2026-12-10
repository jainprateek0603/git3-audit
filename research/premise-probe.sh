#!/usr/bin/env bash
# Empirical probe of Git 3.0-relevant behaviour on the local git. Isolated from user config.
set -u
W="$1"; rm -rf "$W"; mkdir -p "$W"; cd "$W" || exit 1
export HOME="$W/home"; mkdir -p "$HOME"
export GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL="$W/home/gitconfig"; : > "$GIT_CONFIG_GLOBAL"
export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@t GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@t
unset GIT_DIR GIT_WORK_TREE
h() { echo; echo "### $*"; }

h "1 default init (no config): branch + hint"
git init -q d0 2>&1 | head -3; git init d0b 2>&1 | grep -i -m2 -E 'master|hint' ; git -C d0 symbolic-ref HEAD

h "2 reftable+sha256 layout"
git init -q --ref-format=reftable --object-format=sha256 r1 && cd r1
echo a > f && git add f && git commit -qm c1 && echo b >> f && git commit -qam c2
echo "HEAD file: $(cat .git/HEAD)"; echo "refs/: $(ls -la .git/refs | tail -n +2 | awk '{print $1, $NF}' | tr '\n' ' ')"
echo "refs/heads type: $(test -f .git/refs/heads && echo FILE || (test -d .git/refs/heads && echo DIR || echo NONE))"
echo "packed-refs exists: $(test -e .git/packed-refs && echo yes || echo no)"; echo "logs/ exists: $(test -e .git/logs && echo yes || echo no)"
echo "reftable/: $(ls .git/reftable | tr '\n' ' ')"
echo "rev-parse HEAD len: $(git rev-parse HEAD | tr -d '\n' | wc -c)"; echo "short: $(git rev-parse --short HEAD)"
echo "show-object-format: $(git rev-parse --show-object-format)  show-ref-format: $(git rev-parse --show-ref-format 2>&1)"
echo "symbolic-ref: $(git symbolic-ref HEAD)  branch --show-current: $(git branch --show-current)"
echo "empty tree: $(git hash-object -t tree /dev/null)"; echo "empty blob: $(git hash-object -t blob /dev/null)"
echo "null oid: $(git hash-object --stdin </dev/null | tr '0-9a-f' '0')"
git reset -q --hard HEAD~1; echo "ORIG_HEAD file after reset: $(test -f .git/ORIG_HEAD && echo FILE || echo NOT-A-FILE) rev-parse: $(git rev-parse --short ORIG_HEAD)"
echo "for-each-ref:"; git for-each-ref --format='%(refname) %(objectname:short)'
cd ..

h "3 files+sha1 baseline: ORIG_HEAD, FETCH_HEAD files"
git init -q -b main s1 && cd s1 && echo a > f && git add f && git commit -qm c1 && echo b >> f && git commit -qam c2 && git reset -q --hard HEAD~1
echo "HEAD file: $(cat .git/HEAD)  ORIG_HEAD file: $(test -f .git/ORIG_HEAD && echo FILE || echo NO)"; echo "sha1 empty tree: $(git hash-object -t tree /dev/null)"; cd ..

h "4 reftable: FETCH_HEAD / MERGE_HEAD as files?"
cd r1; git init -q --ref-format=reftable --object-format=sha256 ../r2src && (cd ../r2src && echo z > z && git add z && git commit -qm z)
git fetch -q ../r2src HEAD 2>&1; echo "FETCH_HEAD file: $(test -f .git/FETCH_HEAD && echo FILE || echo NO)"
git checkout -q -b side; echo s > f; git commit -qam side; git checkout -q main 2>/dev/null || git checkout -q master; echo m > f; git commit -qam m; git merge side >/dev/null 2>&1
echo "MERGE_HEAD file: $(test -f .git/MERGE_HEAD && echo FILE || echo NO)"; git merge --abort 2>/dev/null; cd ..

h "5 init sha256 then fetch from sha1 remote"
git init -q --object-format=sha256 x256 && git -C x256 remote add origin ../s1 && git -C x256 fetch origin 2>&1 | head -3
h "5b clone sha1 remote with sha256 default env"
GIT_DEFAULT_HASH=sha256 git clone -q s1 c256 2>&1 | head -2; echo "clone format: $(git -C c256 rev-parse --show-object-format)"
h "5c push sha256 repo to sha1 remote"
git init -q --bare -b main s1bare.git && (cd x256 && echo q > q && git add q && git commit -qm q && git push ../s1bare.git HEAD:refs/heads/main 2>&1 | head -3)

h "6 removed commands on this version"
cd s1
git whatchanged -1 2>&1 | head -3; echo "exit=$?"
git whatchanged --i-still-use-this -1 >/dev/null 2>&1; echo "whatchanged --i-still-use-this exit=$?"
echo "$(git rev-parse HEAD)" | git name-rev --stdin 2>&1 | head -2; echo "$(git rev-parse HEAD)" | git name-rev --annotate-stdin 2>&1 | head -1
git pack-redundant --all 2>&1 | head -2
git rev-parse "$(git rev-parse HEAD | tr a-f A-F)" 2>&1 | head -1
git -c core.commentString=auto commit --allow-empty -qm x 2>&1 | head -2; echo "commentString=auto exit=$?"
mkdir -p .git/info && echo "$(git rev-parse HEAD)" > .git/info/grafts && git log --oneline -1 2>&1 | head -3; rm -f .git/info/grafts
mkdir -p .git/remotes && printf 'URL: ../r2src\n' > .git/remotes/legacy && git ls-remote legacy 2>&1 | head -2; rm -rf .git/remotes
cd ..

h "7 safe.bareRepository=explicit"
git init -q --bare bare.git
git -c safe.bareRepository=explicit -C bare.git rev-parse --git-dir 2>&1 | head -2
(cd bare.git && git -c safe.bareRepository=explicit rev-parse --git-dir 2>&1 | head -2)
git -c safe.bareRepository=explicit --git-dir=bare.git rev-parse --is-bare-repository 2>&1
(cd s1 && git -c safe.bareRepository=explicit rev-parse --is-inside-work-tree 2>&1)
(cd s1/.git && git -c safe.bareRepository=explicit rev-parse --git-dir 2>&1)

h "8 config/env names on this version"
git -c init.defaultRefFormat=reftable init -q e1 && echo "init.defaultRefFormat -> $(git -C e1 rev-parse --show-ref-format)"
git -c init.defaultRefStorageFormat=reftable init -q e2 && echo "init.defaultRefStorageFormat -> $(git -C e2 rev-parse --show-ref-format)"
GIT_DEFAULT_REF_FORMAT=reftable git init -q e3 && echo "GIT_DEFAULT_REF_FORMAT -> $(git -C e3 rev-parse --show-ref-format)"
git -c init.defaultObjectFormat=sha256 init -q e4 && echo "init.defaultObjectFormat -> $(git -C e4 rev-parse --show-object-format)"
GIT_DEFAULT_HASH=sha256 git init -q e5 && echo "GIT_DEFAULT_HASH -> $(git -C e5 rev-parse --show-object-format)"
GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=init.defaultBranch GIT_CONFIG_VALUE_0=main git init -q e6 && echo "GIT_CONFIG_COUNT branch -> $(git -C e6 symbolic-ref --short HEAD)"
git init -q --ref-storage-format=reftable e7 2>&1 | head -1

# Sections 9-11 were added in the verification pass (2026-12-08).
winpath() { if command -v cygpath >/dev/null; then cygpath -m "$1"; else echo "$1"; fi; }
fmt() { git -C "$1" rev-parse --show-object-format; }

h "9 reftable: more pseudorefs, writes to ref files, HEAD overwrite"
git init -q --ref-format=reftable r9 && cd r9
echo a > f && git add f && git commit -qm a && echo b > f && git commit -qam b && echo c > f && git commit -qam c
b0=$(git symbolic-ref --short HEAD)
st() { echo "$1 file: $(test -e ".git/$1" && echo FILE || echo NO)  rev-parse: $(git rev-parse -q --verify "$1" >/dev/null && echo ok || echo none)"; }
git revert --no-edit HEAD~1 >/dev/null 2>&1; st REVERT_HEAD; git revert --abort 2>/dev/null
git checkout -q -b side HEAD~2 && echo d > f && git commit -qam d && git rebase "$b0" >/dev/null 2>&1; st REBASE_HEAD; git rebase --abort 2>/dev/null; git checkout -q "$b0"
git bisect start HEAD HEAD~2 >/dev/null 2>&1; st BISECT_EXPECTED_REV; git bisect reset >/dev/null 2>&1
( echo x > .git/refs/heads/x ) 2>&1 | sed 's/^.*: //' | head -1
mkdir -p .git/refs/tags && git rev-parse HEAD > .git/refs/tags/v1 && echo "refs/tags/v1 written; rev-parse: $(git rev-parse -q --verify refs/tags/v1 || echo not-found)"
echo "$(git rev-parse HEAD) refs/heads/pk" > .git/packed-refs && echo "packed-refs written; rev-parse pk: $(git rev-parse -q --verify refs/heads/pk || echo not-found)"
git branch dev && echo "ref: refs/heads/dev" > .git/HEAD && echo "HEAD overwritten -> symbolic-ref: $(git symbolic-ref --short HEAD) (was $b0)"
cd ..

h "10 precedence: flags > env > -c > GIT_CONFIG_COUNT > repo/global > system"
GIT_DEFAULT_HASH=sha256 git -c init.defaultObjectFormat=sha1 init -q p1; echo "env sha256 vs -c sha1        -> $(fmt p1)"
GIT_DEFAULT_HASH=sha256 git init -q --object-format=sha1 p2; echo "env sha256 vs flag sha1      -> $(fmt p2)"
GIT_DEFAULT_REF_FORMAT=reftable git -c init.defaultRefFormat=files init -q p3; echo "env reftable vs -c files     -> $(git -C p3 rev-parse --show-ref-format)"
git config --global init.defaultObjectFormat sha1
GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=init.defaultObjectFormat GIT_CONFIG_VALUE_0=sha256 git init -q p4; echo "global sha1 vs COUNT sha256  -> $(fmt p4)"
GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=init.defaultObjectFormat GIT_CONFIG_VALUE_0=sha256 git -c init.defaultObjectFormat=sha1 init -q p5; echo "-c sha1 vs COUNT sha256      -> $(fmt p5)"
printf '[init]\n\tdefaultObjectFormat = sha256\n\tdefaultBranch = main\n[safe]\n\tbareRepository = explicit\n' > sys3
printf '[init]\n\tdefaultBranch = trunk\n' > orig
printf '[init]\n\tdefaultBranch = main\n[include]\n\tpath = %s\n' "$(winpath "$PWD/orig")" > sys3inc
( unset GIT_CONFIG_NOSYSTEM; export GIT_CONFIG_SYSTEM="$PWD/sys3"
  git init -q p6; echo "SYSTEM sha256 vs global sha1 -> $(fmt p6)"
  : > "$GIT_CONFIG_GLOBAL"; git init -q p7; echo "SYSTEM only                  -> $(fmt p7), branch $(git -C p7 symbolic-ref --short HEAD)"
  git init -q --bare p8.git; git -C p8.git rev-parse --git-dir >/dev/null 2>&1 && echo "SYSTEM bare explicit         -> allowed" || echo "SYSTEM bare explicit         -> refused"
  GIT_CONFIG_SYSTEM="$PWD/sys3inc" git init -q p9; echo "SYSTEM main, include(trunk)  -> $(git -C p9 symbolic-ref --short HEAD)"
  echo "system config path          -> $(env -u GIT_CONFIG_SYSTEM GIT_EDITOR=echo git config --system --edit 2>&1)" )

h "11 safe.bareRepository=explicit: what still works inside a bare dir"
( cd bare.git
  for c in "version" "config --global --list" "ls-remote ../s1" "init -q ../n11" "rev-parse --git-dir" "--bare rev-parse --git-dir"; do
    printf '%-28s ' "$c"; git -c safe.bareRepository=explicit $c >/dev/null 2>&1 && echo ok || echo REFUSED; done
  printf '%-28s ' "clone ../s1 ../c11"; git -c safe.bareRepository=explicit clone -q ../s1 ../c11 >/dev/null 2>&1 && echo ok || echo REFUSED
  printf '%-28s ' "GIT_DIR=. rev-parse"; GIT_DIR=. git -c safe.bareRepository=explicit rev-parse --git-dir >/dev/null 2>&1 && echo ok || echo REFUSED )
