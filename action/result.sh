#!/usr/bin/env bash
# Fail the step for the findings of the scan and for the simulated command, now
# that the upload is done. Each has its own message.
set -euo pipefail

# shellcheck source=action/lib.sh
. "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/lib.sh"

status=0
case $EXIT_CODE in
  0) ;;
  1)
    echo "git3-audit: findings at or above the fail-on level, or an ignore without a rule; see the scan step and the summary"
    status=1
    ;;
  *)
    echo "git3-audit: no result from the scan"
    status=2
    ;;
esac

if [ -n "$INPUT_SIMULATE" ]; then
  case $SIMULATE_RESULT in
    passed) echo "git3-audit simulate: $SIMULATE_TEXT" ;;
    failed)
      printf '::error title=git3-audit simulate::%s\n' "$(escape "$SIMULATE_TEXT")"
      [ "$status" != 0 ] || status=1
      ;;
    *)
      echo "git3-audit: no result from the simulation"
      status=2
      ;;
  esac
fi
exit "$status"
