#!/usr/bin/env bash
# Applique les réglages de livraison du dépôt GitHub (idempotent).
#
# Usage : GH_TOKEN=<token> scripts/setup-repo.sh [owner/repo]
# Permissions du token (fine-grained) : Administration RW.
#
# - merge : squash uniquement, auto-merge autorisé, branche supprimée après merge ;
# - ruleset `main` : PR obligatoire, checks requis (CI + `agent-review`), branche à jour,
#   ni force-push ni suppression. Voir CONTRIBUTING.md.
set -euo pipefail

REPO="${1:-cblgn/ai-watcher}"
RULESET_NAME="main-protection"
REQUIRED_CHECKS=(check deny secrets agent-review)

gh api -X PATCH "repos/$REPO" \
  -F allow_squash_merge=true \
  -F allow_merge_commit=false \
  -F allow_rebase_merge=false \
  -F allow_auto_merge=true \
  -F delete_branch_on_merge=true \
  -F allow_update_branch=true \
  -f squash_merge_commit_title=PR_TITLE \
  -f squash_merge_commit_message=PR_BODY \
  --silent
echo "Options de merge appliquées."

checks_json=$(printf '{"context":"%s"},' "${REQUIRED_CHECKS[@]}")
ruleset=$(cat <<JSON
{
  "name": "$RULESET_NAME",
  "target": "branch",
  "enforcement": "active",
  "conditions": { "ref_name": { "include": ["~DEFAULT_BRANCH"], "exclude": [] } },
  "rules": [
    { "type": "deletion" },
    { "type": "non_fast_forward" },
    { "type": "pull_request", "parameters": {
        "required_approving_review_count": 0,
        "dismiss_stale_reviews_on_push": false,
        "require_code_owner_review": false,
        "require_last_push_approval": false,
        "required_review_thread_resolution": false,
        "allowed_merge_methods": ["squash"] } },
    { "type": "required_status_checks", "parameters": {
        "strict_required_status_checks_policy": true,
        "required_status_checks": [${checks_json%,}] } }
  ]
}
JSON
)

existing=$(gh api --paginate "repos/$REPO/rulesets?includes_parents=false" \
  --jq ".[] | select(.name == \"$RULESET_NAME\") | .id")
if [ -n "$existing" ]; then
  gh api -X PUT "repos/$REPO/rulesets/$existing" --input - --silent <<<"$ruleset"
  echo "Ruleset $RULESET_NAME mis à jour (id $existing)."
else
  gh api -X POST "repos/$REPO/rulesets" --input - --silent <<<"$ruleset"
  echo "Ruleset $RULESET_NAME créé."
fi
