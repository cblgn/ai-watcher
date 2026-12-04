# Agentic Engineering Observatory

Veille personnelle sur l'évolution de l'ingénierie logicielle assistée par agents IA :
outils (Claude Code, Codex, Antigravity, Cursor, OpenCode…) et surtout pratiques
(harness et context engineering, SDD, skills, hooks, MCP, multi-agents, évaluations…).

Monolithe Rust, données SQLite reconstruites depuis un export JSONL versionné, site
statique Zola + Pagefind publié sur Netlify. Aucun backend, aucun LLM obligatoire.

> État : **M1 (socle)**. La collecte (M2) et le site (M3) ne sont pas encore implémentés.
> Voir [docs/roadmap.md](docs/roadmap.md).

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
$B stats
```

Options globales : `--config-dir <dir>` (défaut `config`), `--db <fichier>`,
`--log-format text|json`, `-v`/`-vv`. Les logs vont sur stderr, les résultats sur stdout ;
`RUST_LOG` remplace le niveau par défaut.

Codes de sortie : `0` succès (avertissements possibles), `1` erreur d'exécution,
`2` configuration invalide.

## Configuration

| Fichier | Contenu |
|---------|---------|
| `config/settings.toml` | HTTP (user-agent, timeouts, débit), chemins, rétention |
| `config/sources.toml` | Sources et stratégie de collecte (`feed`, `github_releases`, `sitemap`, `html_list`) |
| `config/topics.toml` | Taxonomie contrôlée et mots-clés de classification |

Ajouter une source utilisant une stratégie existante ne demande que du TOML, puis
`observatory sources validate`. Avant toute collecte réelle, remplacer `OWNER/REPO` dans
`settings.http.user_agent` par l'URL publique du projet.

## Données

- `observatory.db` : base de travail, jamais versionnée.
- `data/` : export JSONL, la référence durable. Il vit sur la branche git `data`, jamais
  sur `main` (ADR-0002). Une base inchangée produit un export identique octet pour octet.

## Développement

```bash
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
```

Documentation : [architecture](docs/architecture.md), [modèle de données](docs/data-model.md),
[roadmap](docs/roadmap.md), [décisions](docs/decisions/).
