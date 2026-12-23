#!/usr/bin/env bash
# Run the command of the input `simulate` with the defaults of Git 3.0. Its
# failure does not fail this step; result.sh does. install.sh has checked the
# inputs and refused the events that must not run foreign code.
set -euo pipefail

# shellcheck source=action/lib.sh
. "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/lib.sh"

work=$(mktemp -d "$RUNNER_TEMP/git3-audit-simulate.XXXXXXXX")
script=$work/command.sh
# A file, because Git Bash would rewrite text that looks like a path when it
# passes it to a Windows program.
printf '%s\n' "$INPUT_SIMULATE" >"$script"
# This bash by its path: the first `bash` of Windows can be the one of WSL.
shell=$BASH
if command -v cygpath >/dev/null; then
  shell=$(cygpath -m "$shell")
  script=$(cygpath -m "$script")
fi

args=(simulate)
defaults="all"
if [ -n "$INPUT_SIMULATE_GIT" ]; then
  git=$INPUT_SIMULATE_GIT
  if [ "$git" = git-next ]; then
    git=$GIT_NEXT
    [ -n "$git" ] || fail "simulate-git: git-next was not installed"
  fi
  args+=("--git=$git")
  defaults="those of the Git from simulate-git"
elif [ -n "$INPUT_SIMULATE_ONLY" ]; then
  args+=("--only=${INPUT_SIMULATE_ONLY// /}")
  defaults="only $INPUT_SIMULATE_ONLY"
elif [ -n "$INPUT_SIMULATE_WITHOUT" ]; then
  args+=("--without=${INPUT_SIMULATE_WITHOUT// /}")
  defaults="all but $INPUT_SIMULATE_WITHOUT"
fi

summary=$GITHUB_STEP_SUMMARY
# Run git3-audit without the tokens a workflow may have put into the
# environment, and with scratch files in place of the ones that change later
# steps: what the command writes there must not outlive the simulation.
clean() (
  unset GH_TOKEN GITHUB_TOKEN GH_ENTERPRISE_TOKEN GITHUB_ENTERPRISE_TOKEN \
    ACTIONS_ID_TOKEN_REQUEST_TOKEN ACTIONS_ID_TOKEN_REQUEST_URL ACTIONS_RUNTIME_TOKEN \
    INPUT_SIMULATE INPUT_SIMULATE_ONLY INPUT_SIMULATE_WITHOUT INPUT_SIMULATE_COMPARE \
    INPUT_SIMULATE_GIT GIT_NEXT BINARY
  export GITHUB_ENV=$work/github-env GITHUB_PATH=$work/github-path \
    GITHUB_OUTPUT=$work/github-output GITHUB_STATE=$work/github-state \
    GITHUB_STEP_SUMMARY=$work/github-summary
  : >"$GITHUB_ENV"
  : >"$GITHUB_PATH"
  : >"$GITHUB_OUTPUT"
  : >"$GITHUB_STATE"
  : >"$GITHUB_STEP_SUMMARY"
  exec "$@" </dev/null
)

# First with a command that does nothing. So a wrong option or a Git without
# the new defaults is not taken for a failure of the command, and the notes for
# the summary hold no output of the command.
program=$BINARY
if ! notes=$(clean "$program" "${args[@]}" -- "$shell" -c true 2>&1); then
  printf '%s\n' "$notes" >&2
  fail "the simulation could not start, the command was not run"
fi

[ "$INPUT_SIMULATE_COMPARE" = false ] || args+=(--compare)
code=0
# The options of `shell: bash` in a workflow.
clean "$program" "${args[@]}" -- "$shell" --noprofile --norc -eo pipefail "$script" || code=$?

result=failed
if [ "$INPUT_SIMULATE_COMPARE" = true ]; then
  case $code in
    0) result=passed text="The command passes today and with the defaults of Git 3.0." ;;
    1) text="The command passes today and fails with the defaults of Git 3.0." ;;
    2) text="The command already fails today, so this says nothing about Git 3.0." ;;
    3) result=passed text="The command fails today and passes with the defaults of Git 3.0." ;;
    *) text="The comparison did not finish (exit status $code)." ;;
  esac
else
  case $code in
    0) result=passed text="The command passes with the defaults of Git 3.0." ;;
    *) text="The command fails with the defaults of Git 3.0 (exit status $code). It may also fail without them: simulate-compare tells." ;;
  esac
fi

# Text for a <pre> block: no markup, no control characters.
html() {
  LC_ALL=C tr -d '\000-\010\013-\037\177' |
    LC_ALL=C sed -e 's/&/\&amp;/g' -e 's/</\&lt;/g' -e 's/>/\&gt;/g'
}
{
  printf '### git3-audit simulate: %s\n\n%s\n\n<pre>\n' "$result" "$text"
  printf '%s\n' "$INPUT_SIMULATE" | html
  printf '</pre>\n\n<details><summary>Simulated defaults</summary>\n\n<pre>\n'
  printf 'asked for: %s\n' "$defaults" | html
  printf '%s\n' "$notes" | sed '/^git3-audit: simulate: running: /d' | html
  printf '</pre>\n\n</details>\n'
} >>"$summary"

echo "git3-audit simulate: $text"
set_output exit-code "$code"
set_output result "$result"
set_output text "$text"
