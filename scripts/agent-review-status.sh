#!/usr/bin/env bash
# Pose le statut de commit `agent-review` sur le dernier commit d'une PR.
#
# Usage : GH_TOKEN=<token> scripts/agent-review-status.sh <pr> <pending|success|failure> "<description>"
# Permission du token : Commit statuses RW. Voir CONTRIBUTING.md, « Review et merge ».
set -euo pipefail

USAGE="usage : scripts/agent-review-status.sh <pr> <pending|success|failure> [description]"
PR="${1:?$USAGE}"
STATE="${2:?$USAGE}"
DESCRIPTION="${3:-}"
REPO="${REPO:-cblgn/ai-watcher}"

case "$STATE" in
  pending|success|failure) ;;
  *) echo "état invalide : $STATE (pending|success|failure)" >&2; exit 2 ;;
esac

sha=$(gh pr view "$PR" -R "$REPO" --json headRefOid --jq .headRefOid)
url=$(gh pr view "$PR" -R "$REPO" --json url --jq .url)
gh api -X POST "repos/$REPO/statuses/$sha" \
  -f state="$STATE" \
  -f context=agent-review \
  -f description="${DESCRIPTION:0:140}" \
  -f target_url="$url" \
  --silent
echo "agent-review=$STATE sur ${sha:0:7} (PR #$PR)"
