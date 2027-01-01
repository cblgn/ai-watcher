# Modèle de données

Statut : **proposition Phase 0**. Moteur : SQLite (rusqlite, `bundled`).
SQLite est la base de travail ; la référence durable est l'export JSONL
(voir [ADR-0002](./decisions/0002-persistance.md)).

## Principes

- **Identifiants stables, textuels, lisibles** :
  - `sources.id`, `topics.id`, `observations.id` : slugs déclarés en config ou dans `editorial/`.
  - `articles.id` : `a_` + 16 caractères hex du SHA-256 de l'URL canonique **à la
    première découverte**. L'id est stocké et ne sera jamais recalculé, même si
    les règles de canonicalisation évoluent.
  - `collection_runs.id` : `r_` + horodatage UTC (`r_20261204T051700Z`).
  - Ces ids sont stables entre runs et entre l'import et l'export, et servent
    d'URL de page sur le site.
- **Dates** : TEXT RFC 3339 en UTC (`2026-12-04T05:17:00Z`). Tri lexicographique = tri chronologique.
- **Config = vérité pour les sources et thèmes** : les tables `sources` et `topics`
  sont des miroirs synchronisés à chaque exécution. Une source supprimée de la
  config est marquée `retired_at`, sans suppression, afin de garder la provenance.
- **Pas de texte intégral** : extrait court et empreinte du contenu uniquement
  (voir [ADR-0007](./decisions/0007-pas-de-texte-integral.md)).
- **Provenance** : on ne fusionne jamais au point de perdre une source. Les
  sightings conservent chaque observation d'un article par une source.
- `PRAGMA foreign_keys = ON`, `journal_mode = WAL` en local, `STRICT` tables.

## Diagramme

```
sources 1─* article_sightings *─1 articles 1─* article_versions
   │                                  │ 1
   │                                  ├─* article_topics *─1 topics
source_runs *─1 collection_runs       ├─* observation_articles *─1 observations 1─* observation_events
   │                                  └─* llm_analyses
source_state (1─1 sources)          digests
```

## Schéma initial (`migrations/0001_init.sql`)

```sql
CREATE TABLE sources (
  id               TEXT PRIMARY KEY,               -- slug, ex. 'anthropic-engineering'
  name             TEXT NOT NULL,
  url              TEXT NOT NULL,
  kind             TEXT NOT NULL,                  -- rss_atom | github_releases | changelog_html | blog | community | ...
  strategy         TEXT NOT NULL,                  -- feed | github_releases | sitemap | html_list | hn_algolia | github_search | x_account
  category         TEXT NOT NULL,                  -- official | engineering_blog | practitioner | media | community | project
  trust_level      TEXT NOT NULL CHECK (trust_level IN ('primary','secondary','community')),
  priority         INTEGER NOT NULL CHECK (priority BETWEEN 1 AND 3),
  enabled          INTEGER NOT NULL CHECK (enabled IN (0,1)),
  update_frequency TEXT NOT NULL,                  -- ex. '1d', '6h'
  limits           TEXT,                           -- limites connues du connecteur (affichées sur le site)
  config_hash      TEXT NOT NULL,                  -- détecte un changement de config
  first_seen_at    TEXT NOT NULL,
  retired_at       TEXT
) STRICT;

-- État mutable de collecte, séparé du miroir de config.
CREATE TABLE source_state (
  source_id            TEXT PRIMARY KEY REFERENCES sources(id),
  etag                 TEXT,
  last_modified        TEXT,
  last_attempt_at      TEXT,
  last_success_at      TEXT,
  consecutive_failures INTEGER NOT NULL DEFAULT 0,
  status               TEXT NOT NULL DEFAULT 'ok' CHECK (status IN ('ok','degraded','failing','blocked')),
  last_error           TEXT
) STRICT;

CREATE TABLE articles (
  id                 TEXT PRIMARY KEY,             -- a_<hash16>
  canonical_url      TEXT NOT NULL UNIQUE,
  title              TEXT NOT NULL,                -- titre de la version courante
  content_kind       TEXT NOT NULL,                -- post | release | release_patch | changelog_entry | discussion | doc
  language           TEXT,                         -- 'en', 'fr'... si détectable
  published_at       TEXT,                         -- peut être inconnu
  source_updated_at  TEXT,
  first_seen_at      TEXT NOT NULL,
  last_seen_at       TEXT NOT NULL,
  primary_source_id  TEXT NOT NULL REFERENCES sources(id),  -- première source / source la plus fiable
  score              INTEGER NOT NULL DEFAULT 0,
  score_details      TEXT NOT NULL DEFAULT '{}',   -- JSON : facteurs et poids
  scoring_version    INTEGER NOT NULL DEFAULT 1,
  possible_duplicate_of TEXT REFERENCES articles(id) -- similarité de titre : signal, jamais fusion
) STRICT;
CREATE INDEX idx_articles_published ON articles(published_at);
CREATE INDEX idx_articles_first_seen ON articles(first_seen_at);
CREATE INDEX idx_articles_source ON articles(primary_source_id);
CREATE INDEX idx_articles_score ON articles(score);

-- Chaque fois qu'une source « voit » un article (provenance, confirmation multi-sources).
CREATE TABLE article_sightings (
  article_id     TEXT NOT NULL REFERENCES articles(id) ON DELETE CASCADE,
  source_id      TEXT NOT NULL REFERENCES sources(id),
  external_id    TEXT,                             -- guid RSS, id release GitHub, objectID HN
  item_url       TEXT NOT NULL,                    -- URL telle que vue dans la source
  first_seen_at  TEXT NOT NULL,
  last_seen_at   TEXT NOT NULL,
  PRIMARY KEY (article_id, source_id)
) STRICT;
CREATE UNIQUE INDEX idx_sightings_external ON article_sightings(source_id, external_id)
  WHERE external_id IS NOT NULL;

-- Une version uniquement quand l'empreinte change.
CREATE TABLE article_versions (
  article_id     TEXT NOT NULL REFERENCES articles(id) ON DELETE CASCADE,
  version_no     INTEGER NOT NULL,
  fetched_at     TEXT NOT NULL,
  title          TEXT NOT NULL,
  excerpt        TEXT,                             -- <= 600 caractères, texte brut
  content_hash   TEXT NOT NULL,                    -- sha256 du texte normalisé
  content_length INTEGER,                          -- en caractères, pour info
  PRIMARY KEY (article_id, version_no),
  UNIQUE (article_id, content_hash)
) STRICT;
CREATE INDEX idx_versions_hash ON article_versions(content_hash);

CREATE TABLE topics (
  id          TEXT PRIMARY KEY,                    -- 'mcp', 'claude-code', ...
  label_fr    TEXT NOT NULL,
  kind        TEXT NOT NULL CHECK (kind IN ('tool','practice','domain')),
  parent_id   TEXT REFERENCES topics(id),
  core        INTEGER NOT NULL DEFAULT 1,          -- thème cœur pour le score
  retired_at  TEXT
) STRICT;

CREATE TABLE article_topics (
  article_id  TEXT NOT NULL REFERENCES articles(id) ON DELETE CASCADE,
  topic_id    TEXT NOT NULL REFERENCES topics(id),
  method      TEXT NOT NULL CHECK (method IN ('rule','llm','manual')),
  evidence    TEXT,                                -- id de règle, ou llm_analyses.id
  confidence  REAL,                                -- NULL pour les règles
  assigned_at TEXT NOT NULL,
  PRIMARY KEY (article_id, topic_id, method)
) STRICT;
CREATE INDEX idx_article_topics_topic ON article_topics(topic_id, article_id);

-- Observations : source éditoriale = editorial/observations/*.toml (ADR-0006).
CREATE TABLE observations (
  id            TEXT PRIMARY KEY,
  title         TEXT NOT NULL,
  description   TEXT NOT NULL,
  topic_id      TEXT NOT NULL REFERENCES topics(id),
  status        TEXT NOT NULL CHECK (status IN ('emerging','confirmed','mainstream','declining','disputed')),
  confidence    TEXT NOT NULL CHECK (confidence IN ('low','medium','high')),
  maturity      TEXT NOT NULL CHECK (maturity IN ('experimental','early','established')),
  first_seen_at TEXT NOT NULL,                     -- calculé : plus ancien article lié
  last_seen_at  TEXT NOT NULL,                     -- calculé : plus récent article lié
  updated_at    TEXT NOT NULL
) STRICT;

CREATE TABLE observation_articles (
  observation_id TEXT NOT NULL REFERENCES observations(id) ON DELETE CASCADE,
  article_id     TEXT NOT NULL REFERENCES articles(id),
  stance         TEXT NOT NULL CHECK (stance IN ('supports','contradicts','context')),
  note           TEXT,
  added_at       TEXT NOT NULL,
  added_by       TEXT NOT NULL CHECK (added_by IN ('manual','llm_suggestion_accepted')),
  PRIMARY KEY (observation_id, article_id)
) STRICT;

-- Historique d'évolution d'une observation (statut, confiance...).
CREATE TABLE observation_events (
  observation_id TEXT NOT NULL REFERENCES observations(id) ON DELETE CASCADE,
  at             TEXT NOT NULL,
  field          TEXT NOT NULL,
  old_value      TEXT,
  new_value      TEXT,
  reason         TEXT,
  PRIMARY KEY (observation_id, at, field)
) STRICT;

CREATE TABLE collection_runs (
  id           TEXT PRIMARY KEY,                   -- r_20261204T051700Z
  started_at   TEXT NOT NULL,
  finished_at  TEXT,
  trigger      TEXT NOT NULL CHECK (trigger IN ('schedule','manual','local')),
  dry_run      INTEGER NOT NULL CHECK (dry_run IN (0,1)),
  status       TEXT NOT NULL CHECK (status IN ('running','ok','partial','failed')),
  app_version  TEXT NOT NULL,
  summary      TEXT NOT NULL DEFAULT '{}'          -- JSON : compteurs agrégés
) STRICT;
CREATE INDEX idx_runs_started ON collection_runs(started_at);

CREATE TABLE source_runs (
  run_id         TEXT NOT NULL REFERENCES collection_runs(id) ON DELETE CASCADE,
  source_id      TEXT NOT NULL REFERENCES sources(id),
  status         TEXT NOT NULL CHECK (status IN ('ok','not_modified','skipped','error','blocked')),
  http_status    INTEGER,
  items_seen     INTEGER NOT NULL DEFAULT 0,
  items_new      INTEGER NOT NULL DEFAULT 0,
  items_updated  INTEGER NOT NULL DEFAULT 0,
  duplicates     INTEGER NOT NULL DEFAULT 0,
  duration_ms    INTEGER NOT NULL,
  error          TEXT,
  PRIMARY KEY (run_id, source_id)
) STRICT;

CREATE TABLE digests (
  id            TEXT PRIMARY KEY,                  -- 'weekly-2026-W49'
  kind          TEXT NOT NULL CHECK (kind IN ('weekly')),
  period_start  TEXT NOT NULL,
  period_end    TEXT NOT NULL,
  generated_at  TEXT NOT NULL,
  generator     TEXT NOT NULL,                     -- 'deterministic' | 'llm'
  llm_analysis_id TEXT REFERENCES llm_analyses(id),
  body_md       TEXT NOT NULL,
  article_ids   TEXT NOT NULL                      -- JSON array : traçabilité
) STRICT;

CREATE TABLE llm_analyses (
  id             TEXT PRIMARY KEY,                 -- l_<hash>
  target_type    TEXT NOT NULL CHECK (target_type IN ('article','digest','observation')),
  target_id      TEXT NOT NULL,
  task           TEXT NOT NULL,                    -- summary_fr | topics | content_nature | claims
  prompt_version TEXT NOT NULL,
  provider       TEXT NOT NULL,
  model          TEXT NOT NULL,                    -- identifiant exact renvoyé par l'API
  input_hash     TEXT NOT NULL,
  output         TEXT NOT NULL,                    -- JSON
  tokens_in      INTEGER,
  tokens_out     INTEGER,
  created_at     TEXT NOT NULL,
  UNIQUE (target_type, target_id, task, prompt_version, model, input_hash)
) STRICT;
CREATE INDEX idx_llm_target ON llm_analyses(target_type, target_id);
```

Note : `llm_analyses` est créée dès la migration 1 bien que remplie en Phase 5,
afin que `digests` puisse la référencer. Alternative : la créer avec une
migration 2. Les deux conviennent.

## Choix de modélisation discutables (à valider)

1. **`article_sightings` n'est pas dans la liste minimale de la spec.** Il est
   indispensable pour « plusieurs sources confirment une même information » sans
   dupliquer les articles.
2. **`source_state` et `source_runs` en plus.** Ils séparent l'état de collecte
   (ETag, échecs) du miroir de config, et le bilan par source du bilan global.
3. **`observation_events`** répond à « conserver comment une observation a évolué ».
   Les événements sont générés par diff entre deux versions du fichier éditorial.
4. **Pas de `content` intégral** dans `article_versions`.

## Transactions et intégrité

- Une transaction par source et par run : un échec en cours de traitement ne
  laisse pas d'article sans sighting ni version.
- La synchronisation de config (`sources`, `topics`) se fait dans une transaction en début de run.
- Les writes sont idempotents (`INSERT ... ON CONFLICT DO UPDATE`) : rejouer un
  run sur les mêmes réponses HTTP ne change rien. Ce comportement sera vérifié par un test.

## Migrations

- Fichiers SQL numérotés dans `migrations/`, embarqués via `include_str!`,
  appliqués au démarrage et suivis par `PRAGMA user_version`.
- Tests : base vide → dernière version ; migration N-1 → N sur un jeu de
  données de fixture ; vérification `PRAGMA foreign_key_check` et `integrity_check`.
- Comme la base est reconstruite depuis le JSONL à chaque run, une migration
  s'accompagne si nécessaire d'une évolution du format d'export, versionnée dans
  `data/meta.json` (`format_version`). L'import accepte la version N-1.

## Export JSONL (format de référence)

Implémenté en M1 (`src/store/export.rs`). **Toutes** les tables sont exportées, une
ligne JSON par enregistrement, clés triées, lignes triées par clé primaire :

```
data/
├── meta.json                    # {"format_version": 1, "schema_version": N}
├── sources.jsonl                # miroir de config + état (retrait), nécessaire aux références
├── source_state.jsonl
├── topics.jsonl
├── observations.jsonl, observation_articles.jsonl, observation_events.jsonl, digests.jsonl
├── articles/2026-12.jsonl       # partition par first_seen_at
├── article_sightings/2026-12.jsonl   # first_seen_at
├── article_versions/2026-12.jsonl    # fetched_at
├── article_topics/2026-12.jsonl      # assigned_at
├── collection_runs/2026-12.jsonl     # started_at
├── source_runs/2026-12.jsonl         # started_at du run parent
└── llm_analyses/2026-12.jsonl        # created_at
```

Choix faits à l'implémentation (écarts avec la proposition initiale) :
- **Format plat, une table par fichier**, au lieu d'articles imbriqués : le code
  d'export et d'import est générique, et une nouvelle colonne ne demande aucun changement.
  Un test vérifie que toute table du schéma est déclarée dans l'export.
- **Pas d'`exported_at` ni d'`app_version`** dans `meta.json` : un run sans nouveauté
  doit produire un export identique octet pour octet (testé).
- **Sources, thèmes et observations sont exportés** : une source retirée de la
  config reste référencée par des articles, et l'historique `observation_events` ne
  peut pas être recalculé. La config et `editorial/` restent la vérité, réappliquée
  à chaque exécution.
- **L'import est tout ou rien** : base vide exigée, colonnes vérifiées contre le schéma,
  clés étrangères vérifiées avant commit.

## Rétention (configurable, `settings.toml`)

| Donnée | Défaut |
|--------|--------|
| Articles, versions, sightings, topics | illimité (petits) |
| `source_runs` | 180 jours |
| `collection_runs` | illimité (résumé seulement) |
| `llm_analyses` obsolètes (prompt ou modèle remplacé) | conservées 1 an puis purgées |
| Articles de sources `community` sans score ≥ seuil | 1 an (Phase 6) |

`observatory gc [--dry-run]` applique la politique et affiche ce qui serait supprimé.
