#!/usr/bin/env bash
# Fail the step for the findings of the scan, now that the upload is done.
set -euo pipefail

case $EXIT_CODE in
  0) ;;
  1)
    echo "git3-audit: findings at or above the fail-on level, or an ignore without a rule; see the scan step and the summary"
    exit 1
    ;;
  *)
    echo "git3-audit: no result from the scan"
    exit 2
    ;;
esac
