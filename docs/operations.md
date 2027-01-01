# Exploitation et maintenance

Ce document décrit les procédures courantes pour exploiter l'observatoire :
exécuter le pipeline en local, ajouter une source, restaurer la base depuis la
branche `data`, réactiver un cron désactivé, et suivre les quotas.

---

## 1. Exécuter le pipeline en local

Prérequis : Rust (toolchain épinglée dans `rust-toolchain.toml`), `zola` (0.23.6) et `pagefind` (1.6.0).

```bash
# 1. Valider la configuration
cargo run --locked -- sources validate

# 2. Importer un export existant (optionnel, si la branche data est clonée dans ./data)
cargo run --locked -- db import --dir data

# 3. Collecter les sources (ajouter --dry-run pour simuler sans écrire)
cargo run --locked -- crawl --all --report run.json

# 4. Exporter l'état déterministe
cargo run --locked -- db export --dir data

# 5. Générer le site statique et l'index de recherche
cargo run --locked -- build --output site/content
zola --root site build
pagefind --site site/public

# Prévisualisation locale
zola --root site serve
```

Ne jamais pousser manuellement sur la branche `data` : le workflow `pipeline.yml` est
l'unique écrivain (`concurrency: observatory`, ADR-0002).

---

## 2. Restaurer la base depuis la branche `data`

La base SQLite (`observatory.db`) est reconstruite intégralement à partir des fichiers
JSONL versionnés sur la branche `data`.

```bash
# Supprimer la base locale corrompue ou obsolète
rm -f observatory.db observatory.db-wal observatory.db-shm

# Récupérer la branche data (ou un commit antérieur précis)
git clone --branch data --single-branch https://github.com/cblgn/ai-watcher.git data
# Optionnel : revenir à un état antérieur
# git -C data checkout <commit-sha>

# Reconstruire la base et vérifier son intégrité
cargo run --locked -- db import --dir data
cargo run --locked -- stats
```

Pour revenir en arrière en production sur la branche `data` (opération exceptionnelle à
effectuer hors fenêtre cron, après désactivation temporaire du workflow), créer un commit
de revert sur `data`, réactiver le workflow puis lancer `pipeline.yml` via
`workflow_dispatch` avec `force_deploy: true`.

---

## 3. Ajouter une source

Si la source utilise une stratégie existante (`feed`, `github_releases`, `html_list`, `sitemap`, `hn_algolia`, `github_search`, `x_account`),
aucune modification du code Rust n'est nécessaire (ADR-0005) :

1. Ajouter un bloc `[[sources]]` dans `config/sources.toml` en documentant impérativement
   le champ `limits`.
2. Vérifier la syntaxe et les sélecteurs :
   ```bash
   cargo run --locked -- sources validate
   ```
3. Tester en simulation sur cette source :
   ```bash
   cargo run --locked -- crawl --source <id> --dry-run
   ```
4. Ouvrir une PR sur `main`. La source sera synchronisée automatiquement au prochain run.

### Comptes X

Chaque compte suivi est une source `x_account` ([ADR-0008](decisions/0008-comptes-x.md)). La
collecte ne démarre que si le secret `X_BEARER_TOKEN` existe ; d'ici là ces sources sont
marquées `degraded` avec la raison, sans requête ni dépense.

**Activer :**
1. Créer une application sur <https://developer.x.com/> et acheter des crédits.
2. Dans la console X, fixer un **plafond de dépense** par cycle de facturation.
3. Enregistrer le *Bearer Token* dans *Settings > Secrets and variables > Actions* sous le nom
   `X_BEARER_TOKEN`, jamais dans le dépôt.

**Ajouter un compte :** copier un bloc `x_account` de `config/sources.toml` et changer `id`,
`name`, `url`, `username` et `display_name`. `keywords` réduit le bruit et la facture : les
posts sans ces mots ne sont ni lus ni payés.

**Coût** (0,005 $ par post lu au 2027-01-01) : au plus `comptes × max_posts × 30 × 0,005 $`
par mois pour une collecte quotidienne, soit 15 $ pour 10 comptes à 10 posts. Une relance
manuelle ou un `crawl --dry-run` lit aussi des posts. L'erreur `HTTP 402` signale des crédits
épuisés.

**Arrêter :** supprimer le secret, ou passer les sources à `enabled = false`.

### Sources particulières : YouTube, Reddit et Lobste.rs

- **YouTube (chaînes de praticiens)** : chaque chaîne YouTube expose un flux Atom officiel
  sans clé API ni scraping :
  `https://www.youtube.com/feeds/videos.xml?channel_id=<CHANNEL_ID>`.
  Il s'ajoute directement avec `strategy = "feed"` et `trust_level = "secondary"`
  (ou `"community"`).
- **Reddit (`r/ClaudeAI`, `r/LocalLLaMA`, `r/codex`…)** : Reddit restreint les accès
  automatisés non authentifiés (`429`/`403` sur les flux `.rss` / `.json` depuis les IP
  d'hébergeurs cloud comme GitHub Actions). Pour intégrer un subreddit de manière conforme
  aux conditions d'utilisation, il faut créer une application Reddit **script / web**
  (OAuth2 client credentials), stocker les identifiants dans les secrets GitHub Actions
  (`REDDIT_CLIENT_ID`, `REDDIT_CLIENT_SECRET`), et implémenter une stratégie dédiée en Rust
  interrogeant l'endpoint authentifié `https://oauth.reddit.com/r/<subreddit>/top.json`
  avec un `User-Agent` dédié (ADR-0005). En l'absence de ces secrets et de cette stratégie,
  aucune collecte Reddit n'est activée par défaut afin d'éviter tout contournement et toute
  source en erreur permanente.
- **Lobste.rs** : `lobste.rs/robots.txt` interdit l'exploration des flux par tag (`/t/*.rss`).
  Conformément à la politique de respect strict de `robots.txt` (ADR-0005), aucune source
  Lobste.rs n'est activée tant que cette restriction reste en place.

---

## 4. Réactiver un workflow planifié désactivé (règle des 60 jours)

Sur un dépôt GitHub public, les workflows `schedule` sont automatiquement désactivés
après 60 jours sans activité sur le dépôt (les commits automatiques du bot peuvent ne
pas suffire à réinitialiser ce compteur).

**Symptôme** : aucun nouveau run dans l'onglet **Actions → pipeline** (et la date de
« Dernière collecte » sur `/etat-sources/` n'avance plus lors de publications nouvelles).

**Procédure de réactivation** :
1. Ouvrir l'onglet **Actions → pipeline** sur `https://github.com/cblgn/ai-watcher/actions/workflows/pipeline.yml`.
2. Cliquer sur **Enable workflow** (ou via CLI : `gh workflow enable pipeline.yml`).
3. Lancer une exécution manuelle immédiate :
   ```bash
   gh workflow run pipeline.yml -f force_deploy=true
   ```
4. Vérifier le résumé dans `$GITHUB_STEP_SUMMARY` et la mise à jour de `/etat-sources/`.

---

## 5. Quotas et projection d'utilisation

Hébergement retenu : **GitHub Pages** sur dépôt public (`cblgn/ai-watcher`, ADR-0004).

| Ressource | Plafond gratuit | Usage projeté (1 run/jour) | % du plafond |
|-----------|-----------------|----------------------------|--------------|
| Minutes GitHub Actions (dépôt public) | Illimité | ~3 min × 30 = ~90 min/mois | 0 % (illimité) |
| Déploiements GitHub Pages | 10 builds/heure (soft limit) | ≤ 1 build/jour (0 sans nouveauté) | < 0,5 % |
| Taille du site publié (`public/`) | 1 Go | ~5–15 Mo (HTML + index Pagefind) | < 2 % |
| Bande passante GitHub Pages | 100 Go/mois (soft limit) | < 1 Go/mois (usage personnel) | < 1 % |
| Taille de la branche `data` (JSONL) | 1 Go recommandé par dépôt | ~10–20 Mo/an non compressé (~3 Mo git) | < 1 % |
| API GitHub (`github_releases`) | 1 000 req/h avec `GITHUB_TOKEN` en Actions | 2 req/jour (avec ETag / 304) | < 0,1 % |

La projection reste largement **sous le seuil cible de 60 %** des plafonds gratuits.
Un run sans nouveauté ni changement d'erreur (`items_new + items_updated + sources_in_error == 0`)
ne crée ni commit sur `data` ni déploiement GitHub Pages.
