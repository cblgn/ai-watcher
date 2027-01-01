# Agentic Engineering Observatory

Veille personnelle sur l'évolution de l'ingénierie logicielle assistée par agents IA :
outils (Claude Code, Codex, Antigravity, Cursor, OpenCode…) et surtout pratiques
(harness et context engineering, SDD, skills, hooks, MCP, multi-agents, évaluations…).

Monolithe Rust, données SQLite reconstruites depuis un export JSONL versionné, site
statique Zola + Pagefind publié sur GitHub Pages. Aucun backend, aucun LLM obligatoire.

> **Site publié :** [https://cblgn.github.io/ai-watcher/](https://cblgn.github.io/ai-watcher/)
> ([Par score](https://cblgn.github.io/ai-watcher/top/) · [Articles](https://cblgn.github.io/ai-watcher/articles/) · [Releases](https://cblgn.github.io/ai-watcher/releases/) · [Projets GitHub](https://cblgn.github.io/ai-watcher/projets/) · [Tendances](https://cblgn.github.io/ai-watcher/tendances/) · [État des sources](https://cblgn.github.io/ai-watcher/etat-sources/))
>
> Voir [docs/roadmap.md](docs/roadmap.md) et [docs/operations.md](docs/operations.md).

## Prérequis

- Rust (version épinglée dans `rust-toolchain.toml`, installée automatiquement par rustup) ;
- un compilateur C (`build-essential` sur Debian/Ubuntu) : SQLite est compilé et embarqué.

## Utilisation

```bash
cargo build --release
B=target/release/observatory

$B sources validate          # vérifie config/*.toml, liste toutes les anomalies
$B sources list
$B db migrate                # crée/met à jour observatory.db et y synchronise la config
$B db export --dir data      # export JSONL déterministe
$B db import --dir data      # recharge un export dans une base vide
$B crawl                     # collecte les sources dont la fréquence est échue
$B crawl --all --dry-run     # toutes les sources, sans rien écrire
$B crawl --source anthropic-changelog --report run.json
$B classify --explain a_f9c7232b1b78fccd   # thèmes, preuves et détail du score
$B classify                  # reclasse après une modification de topics.toml
$B rescore                   # recalcule les scores
$B stats
```

Options globales : `--config-dir <dir>` (défaut `config`), `--db <fichier>`,
`--log-format text|json`, `-v`/`-vv`. Les logs vont sur stderr, les résultats sur stdout ;
`RUST_LOG` remplace le niveau par défaut.

Codes de sortie : `0` succès (avertissements ou sources en erreur possibles), `1` erreur
d'exécution, `2` configuration invalide, `3` collecte entièrement en échec (toutes les
sources interrogées en erreur).

La collecte respecte robots.txt (RFC 9309), espace les requêtes vers un même hôte, utilise
les requêtes conditionnelles (ETag, Last-Modified) et réessaie avec backoff sur 429/5xx.
Une source en erreur n'empêche jamais les autres d'être traitées.

## Configuration

| Fichier | Contenu |
|---------|---------|
| `config/settings.toml` | HTTP (user-agent, timeouts, débit), chemins, rétention |
| `config/sources.toml` | Sources et stratégie de collecte (`feed`, `github_releases`, `sitemap`, `html_list`, `hn_algolia`, `github_search`, `x_account`) |
| `config/topics.toml` | Taxonomie contrôlée et mots-clés de classification |

Ajouter une source utilisant une stratégie existante ne demande que du TOML, puis
`observatory sources validate`.

## Données

- `observatory.db` : base de travail, jamais versionnée.
- `data/` : export JSONL, la référence durable. Il vit sur la branche git `data`, jamais
  sur `main` (ADR-0002). Une base inchangée produit un export identique octet pour octet.

## Développement

```bash
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
cargo deny check   # failles, licences et sources des dépendances (cargo-deny)
```

Processus de contribution (PR, review, merge automatique) : [CONTRIBUTING.md](CONTRIBUTING.md).

### Détection de secrets (gitleaks)

La CI analyse tout l'historique à chaque push (job `secrets`). En local, un hook
pre-commit versionné bloque les commits contenant un secret :

```bash
# gitleaks 8.30.1 : binaire officiel, somme de contrôle vérifiée
V=8.30.1; cd "$(mktemp -d)"
curl -fsSLO https://github.com/gitleaks/gitleaks/releases/download/v$V/gitleaks_${V}_linux_x64.tar.gz
curl -fsSLO https://github.com/gitleaks/gitleaks/releases/download/v$V/gitleaks_${V}_checksums.txt
grep " gitleaks_${V}_linux_x64.tar.gz\$" gitleaks_${V}_checksums.txt | sha256sum -c -
tar xzf gitleaks_${V}_linux_x64.tar.gz gitleaks && install -m 755 gitleaks ~/.local/bin/
cd - && git config core.hooksPath .githooks
```

Les secrets (jetons GitHub, Netlify, clés d'API LLM) ne vont jamais dans le dépôt :
secrets GitHub Actions en CI, fichiers hors du projet en local. `.env` et `*.token`
sont ignorés par git par précaution.

Documentation : [architecture](docs/architecture.md), [modèle de données](docs/data-model.md),
[roadmap](docs/roadmap.md), [décisions](docs/decisions/).
