# Contribuer

Le projet est développé par PR successives, une par sous-jalon de
[docs/roadmap.md](docs/roadmap.md). `main` est protégée : aucun push direct.

## Boucle de livraison

1. Branche depuis `main` à jour : `m2/http-client`, `m3/zola-content`…
2. Tests d'abord pour le comportement nouveau, puis implémentation.
3. Vérifications locales :
   ```bash
   cargo fmt --check
   cargo clippy --all-targets --locked -- -D warnings
   cargo test --locked
   cargo deny check
   ```
   Le hook pre-commit (gitleaks) doit être actif : `git config core.hooksPath .githooks`.
4. Push et PR (le template rappelle tests, critères d'acceptation et limites).
5. Review, corrections, puis merge automatique (voir ci-dessous).
6. À la fin de chaque jalon : bilan dans `docs/roadmap.md` et pause pour relecture humaine.

## Review et merge

Le ruleset `main-protection` (appliqué par [scripts/setup-repo.sh](scripts/setup-repo.sh))
exige une PR, une branche à jour et quatre checks verts :

| Check | Rôle |
|-------|------|
| `check` | format, clippy sans avertissement, tests |
| `deny` | cargo-deny : failles RustSec, licences, sources, doublons |
| `secrets` | gitleaks sur tout l'historique |
| `agent-review` | review du diff par un agent IA |

`agent-review` est un statut de commit posé par
[scripts/agent-review-status.sh](scripts/agent-review-status.sh) : `pending` à l'ouverture,
`success` quand la review ne relève plus de problème bloquant, `failure` sinon. Le compte
rendu de la review est publié en commentaire de la PR. Le statut est attaché à un commit :
tout nouveau commit sur la PR, y compris une mise à jour de branche (« Update branch »)
ou un rebase de Dependabot, le fait disparaître. Il faut alors une nouvelle review,
puis relancer le script.

L'auto-merge (squash) est activé sur chaque PR dès son ouverture : GitHub fusionne seul
quand les quatre checks sont verts. Aucune approbation humaine n'est requise.

**Limite assumée** : l'auteur et le reviewer sont des agents IA de la même famille ; ce
n'est pas une review indépendante. Les contre-poids sont la CI stricte et les pauses de
fin de jalon, où le bilan et les PR du jalon sont relus par un humain. Les PR Dependabot
passent par la même review : elles attendent la prochaine session de travail.

## Secrets

Jamais dans le dépôt. Secrets GitHub Actions en CI, fichiers hors du projet en local
(`.env` et `*.token` sont ignorés par git par précaution).
