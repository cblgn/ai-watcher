-- Schéma initial. Voir docs/data-model.md.

CREATE TABLE sources (
  id               TEXT PRIMARY KEY,
  name             TEXT NOT NULL,
  url              TEXT NOT NULL,
  kind             TEXT NOT NULL,
  strategy         TEXT NOT NULL,
  category         TEXT NOT NULL,
  trust_level      TEXT NOT NULL CHECK (trust_level IN ('primary','secondary','community')),
  priority         INTEGER NOT NULL CHECK (priority BETWEEN 1 AND 3),
  enabled          INTEGER NOT NULL CHECK (enabled IN (0,1)),
  update_frequency TEXT NOT NULL,
  limits           TEXT,
  config_hash      TEXT NOT NULL,
  first_seen_at    TEXT NOT NULL,
  retired_at       TEXT
) STRICT;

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
  id                    TEXT PRIMARY KEY,
  canonical_url         TEXT NOT NULL UNIQUE,
  title                 TEXT NOT NULL,
  content_kind          TEXT NOT NULL,
  language              TEXT,
  published_at          TEXT,
  source_updated_at     TEXT,
  first_seen_at         TEXT NOT NULL,
  last_seen_at          TEXT NOT NULL,
  primary_source_id     TEXT NOT NULL REFERENCES sources(id),
  score                 INTEGER NOT NULL DEFAULT 0,
  score_details         TEXT NOT NULL DEFAULT '{}',
  scoring_version       INTEGER NOT NULL DEFAULT 1,
  possible_duplicate_of TEXT REFERENCES articles(id)
) STRICT;
CREATE INDEX idx_articles_published ON articles(published_at);
CREATE INDEX idx_articles_first_seen ON articles(first_seen_at);
CREATE INDEX idx_articles_source ON articles(primary_source_id);
CREATE INDEX idx_articles_score ON articles(score);

CREATE TABLE article_sightings (
  article_id    TEXT NOT NULL REFERENCES articles(id) ON DELETE CASCADE,
  source_id     TEXT NOT NULL REFERENCES sources(id),
  external_id   TEXT,
  item_url      TEXT NOT NULL,
  first_seen_at TEXT NOT NULL,
  last_seen_at  TEXT NOT NULL,
  PRIMARY KEY (article_id, source_id)
) STRICT;
CREATE UNIQUE INDEX idx_sightings_external ON article_sightings(source_id, external_id)
  WHERE external_id IS NOT NULL;

CREATE TABLE article_versions (
  article_id     TEXT NOT NULL REFERENCES articles(id) ON DELETE CASCADE,
  version_no     INTEGER NOT NULL,
  fetched_at     TEXT NOT NULL,
  title          TEXT NOT NULL,
  excerpt        TEXT,
  content_hash   TEXT NOT NULL,
  content_length INTEGER,
  PRIMARY KEY (article_id, version_no),
  UNIQUE (article_id, content_hash)
) STRICT;
CREATE INDEX idx_versions_hash ON article_versions(content_hash);

CREATE TABLE topics (
  id         TEXT PRIMARY KEY,
  label_fr   TEXT NOT NULL,
  kind       TEXT NOT NULL CHECK (kind IN ('tool','practice','domain')),
  parent_id  TEXT REFERENCES topics(id),
  core       INTEGER NOT NULL DEFAULT 1 CHECK (core IN (0,1)),
  retired_at TEXT
) STRICT;

CREATE TABLE article_topics (
  article_id  TEXT NOT NULL REFERENCES articles(id) ON DELETE CASCADE,
  topic_id    TEXT NOT NULL REFERENCES topics(id),
  method      TEXT NOT NULL CHECK (method IN ('rule','llm','manual')),
  evidence    TEXT,
  confidence  REAL,
  assigned_at TEXT NOT NULL,
  PRIMARY KEY (article_id, topic_id, method)
) STRICT;
CREATE INDEX idx_article_topics_topic ON article_topics(topic_id, article_id);

CREATE TABLE observations (
  id            TEXT PRIMARY KEY,
  title         TEXT NOT NULL,
  description   TEXT NOT NULL,
  topic_id      TEXT NOT NULL REFERENCES topics(id),
  status        TEXT NOT NULL CHECK (status IN ('emerging','confirmed','mainstream','declining','disputed')),
  confidence    TEXT NOT NULL CHECK (confidence IN ('low','medium','high')),
  maturity      TEXT NOT NULL CHECK (maturity IN ('experimental','early','established')),
  first_seen_at TEXT NOT NULL,
  last_seen_at  TEXT NOT NULL,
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
  id          TEXT PRIMARY KEY,
  started_at  TEXT NOT NULL,
  finished_at TEXT,
  trigger     TEXT NOT NULL CHECK (trigger IN ('schedule','manual','local')),
  dry_run     INTEGER NOT NULL CHECK (dry_run IN (0,1)),
  status      TEXT NOT NULL CHECK (status IN ('running','ok','partial','failed')),
  app_version TEXT NOT NULL,
  summary     TEXT NOT NULL DEFAULT '{}'
) STRICT;
CREATE INDEX idx_runs_started ON collection_runs(started_at);

CREATE TABLE source_runs (
  run_id        TEXT NOT NULL REFERENCES collection_runs(id) ON DELETE CASCADE,
  source_id     TEXT NOT NULL REFERENCES sources(id),
  status        TEXT NOT NULL CHECK (status IN ('ok','not_modified','skipped','error','blocked')),
  http_status   INTEGER,
  items_seen    INTEGER NOT NULL DEFAULT 0,
  items_new     INTEGER NOT NULL DEFAULT 0,
  items_updated INTEGER NOT NULL DEFAULT 0,
  duplicates    INTEGER NOT NULL DEFAULT 0,
  duration_ms   INTEGER NOT NULL,
  error         TEXT,
  PRIMARY KEY (run_id, source_id)
) STRICT;

CREATE TABLE llm_analyses (
  id             TEXT PRIMARY KEY,
  target_type    TEXT NOT NULL CHECK (target_type IN ('article','digest','observation')),
  target_id      TEXT NOT NULL,
  task           TEXT NOT NULL,
  prompt_version TEXT NOT NULL,
  provider       TEXT NOT NULL,
  model          TEXT NOT NULL,
  input_hash     TEXT NOT NULL,
  output         TEXT NOT NULL,
  tokens_in      INTEGER,
  tokens_out     INTEGER,
  created_at     TEXT NOT NULL,
  UNIQUE (target_type, target_id, task, prompt_version, model, input_hash)
) STRICT;
CREATE INDEX idx_llm_target ON llm_analyses(target_type, target_id);

CREATE TABLE digests (
  id              TEXT PRIMARY KEY,
  kind            TEXT NOT NULL CHECK (kind IN ('weekly')),
  period_start    TEXT NOT NULL,
  period_end      TEXT NOT NULL,
  generated_at    TEXT NOT NULL,
  generator       TEXT NOT NULL CHECK (generator IN ('deterministic','llm')),
  llm_analysis_id TEXT REFERENCES llm_analyses(id),
  body_md         TEXT NOT NULL,
  article_ids     TEXT NOT NULL
) STRICT;
