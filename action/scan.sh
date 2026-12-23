#!/usr/bin/env bash
# Run the scan: annotations and step summary, plus a SARIF file. Findings do
# not fail this step; result.sh does, after the SARIF upload.
set -euo pipefail

# shellcheck source=action/lib.sh
. "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/lib.sh"

work=$(mktemp -d "$RUNNER_TEMP/git3-audit-report.XXXXXXXX")
sarif=$work/git3-audit.sarif

# `--name=value` and `--`: a value that starts with `-` stays a value.
args=(scan --report=github "--report=sarif=$sarif" "--fail-on=$INPUT_FAIL_ON")
[ -z "$INPUT_SARIF_CATEGORY" ] || args+=("--sarif-category=$INPUT_SARIF_CATEGORY")
[ -z "$INPUT_MIN_GIT" ] || args+=("--min-git=$INPUT_MIN_GIT")
[ -z "$INPUT_MIN_CONFIDENCE" ] || args+=("--min-confidence=$INPUT_MIN_CONFIDENCE")
[ -z "$INPUT_FILES_FROM" ] || args+=("--files-from=$INPUT_FILES_FROM")
[ "$INPUT_INLINE_IGNORES" = true ] || args+=(--no-inline-ignores)
[ "$INPUT_REPORT_UNUSED_IGNORES" = false ] || args+=(--report-unused-ignores)
[ "$INPUT_DENY_BLANKET_IGNORES" = false ] || args+=(--deny-blanket-ignores)

config=$INPUT_CONFIG
baseline=$INPUT_BASELINE
if [ "$INPUT_CONFIG_FROM_BASE" = true ]; then
  case $BASE_FOUND in
    true)
      config=$BASE_CONFIG
      baseline=$BASE_BASELINE
      [ -n "$config" ] || args+=(--no-config)
      ;;
    false) ;;
    *) fail "config-from-base: the base commit was not read" ;;
  esac
fi
[ -z "$config" ] || args+=("--config=$config")
[ -z "$baseline" ] || args+=("--baseline=$baseline")

code=0
"$BINARY" "${args[@]}" -- "$INPUT_PATH" || code=$?
case $code in
  0 | 1) ;;
  *) fail "the scan did not finish (exit code $code)" ;;
esac
[ -s "$sarif" ] || fail "the scan wrote no SARIF report"

set_output sarif-file "$sarif"
set_output exit-code "$code"
