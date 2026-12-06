# Roadmap

Statut : **proposition Phase 0**. Chaque jalon se termine par : tests verts,
`cargo clippy -- -D warnings`, `cargo fmt --check`, documentation à jour, et un
court bilan (ce qui marche, limites restantes) ajouté en bas de ce fichier.

Principe : un jalon livre quelque chose d'utilisable. Le site existe dès M3 avec
5 sources, avant toute intelligence.

---

## M0 — Cadrage (en cours)

Livrables : `architecture.md`, `data-model.md`, `roadmap.md`, ADR 0001–0007.

**Critère d'acceptation** : arbitrages A1–A7 tranchés (voir plus bas), ADR
passées de « proposé » à « accepté » ou modifiées.

## M1 — Socle (Phase 1)

- Package Cargo unique, `rust-toolchain.toml`, profil CI.
- `config.rs` : chargement + validation de `settings.toml`, `sources.toml`, `topics.toml`
  (erreurs explicites avec chemin du champ fautif).
- CLI clap : `sources list`, `sources validate`, `stats`, `db migrate`, `db export`, `db import`.
- SQLite + migration 0001 + export/import JSONL.
- tracing (texte en local, JSON avec `--log-format json`).

**Critères d'acceptation**
- `observatory sources validate` détecte : id dupliqué, URL invalide, stratégie
  inconnue, thème inconnu, sélecteurs manquants pour `html_list`.
- Test : migrations sur base vide + `integrity_check` + `foreign_key_check`.
- Test : `import(export(db)) == db` sur un jeu de fixture, et deux exports successifs sont identiques octet pour octet.
- CI GitHub (sans cron) : fmt, clippy, tests.

## M2 — Collecte (Phase 2)

M2a — flux structurés :
- Client HTTP (timeouts, retry/backoff/jitter, `Retry-After`, conditionnel ETag/Last-Modified, UA, délai par hôte).
- Stratégies `feed` et `github_releases`.
- Normalisation, déduplication, versions, classification par règles, score v1.
- `crawl`, `crawl --source`, `crawl --all`, `--dry-run`, `--report`.
- Sources : Simon Willison, OpenAI Developers (filtré Codex), releases `anthropics/claude-code` et `openai/codex`.

M2b — sources sans flux :
- Stratégie `html_list` (et `sitemap`, sans source l'utilisant pour l'instant).
- Sources : Anthropic Engineering et Anthropic Changelog (toutes deux `html_list`).

**Critères d'acceptation**
- Tests wiremock : 200, 304, 404, 429 avec `Retry-After`, 503 puis succès, timeout, flux invalide.
- Tests de parsing sur fixtures réelles enregistrées pour chacune des 5 sources.
- Tests de dédup : même article via 2 sources → 1 article et 2 sightings ; contenu modifié → nouvelle version ; contenu identique → aucune écriture.
- Deux `crawl` successifs sur les mêmes réponses : 0 nouvel article, aucun diff d'export.
- Une source en erreur → statut `partial`, les autres sont traitées, code de sortie documenté.
- Bilan affiché : sources interrogées / en erreur, articles détectés / nouveaux / doublons / qualifiés, durée.
- Alerte si une source `html_list`/`sitemap` renvoie 0 item alors qu'elle en renvoyait avant.
- Revue manuelle : sur 1 semaine de collecte réelle, < 10 % d'articles mal classés sur un échantillon de 30.

## M3 — Site statique (Phase 3)

- `observatory build` → `site/content/`.
- Templates Zola : flux (tri chronologique, score, source, confiance, thèmes, extrait, lien original), page article, pages de taxonomie (thème, outil, source).
- Pagefind : recherche + filtres thème/outil/source/confiance/mois.
- CSS responsive sans framework, mode sombre via `prefers-color-scheme`.
- Page « État des sources » : dernière collecte réussie, erreurs, sources bloquées.

**Critères d'acceptation**
- `zola build` sans avertissement ; Lighthouse mobile ≥ 90 en performance et accessibilité.
- Toute page article affiche l'URL d'origine, la source, le niveau de confiance et les dates de publication et de collecte.
- Les sources `community` sont visuellement distinguées et libellées « signal communautaire ».
- Test snapshot (insta) du front matter généré.
- Aucun texte intégral publié (vérifié par un test qui borne la taille des extraits).

## M4 — Automatisation (Phase 4)

- Workflow `pipeline.yml` (cron + manuel, concurrence 1), branche `data`, commit conditionnel.
- Publication selon l'ADR-0004 (GitHub Pages, ou Netlify avec plafond).
- `netlify.toml` (si Netlify) : headers de sécurité (CSP stricte, `X-Content-Type-Options`, `Referrer-Policy`, `Permissions-Policy`), cache des assets Pagefind.
- `docs/operations.md` : réactiver un cron désactivé, restaurer `data`, ajouter une source, faire tourner en local, quotas en vigueur.

**Critères d'acceptation**
- 14 jours consécutifs de runs automatiques sans intervention.
- Un run sans nouveauté ne crée ni commit ni déploiement.
- Quota d'hébergement projeté < 60 % du gratuit (calcul documenté).
- Restauration testée : supprimer la base, rejouer `import`, retrouver le même site.

## M5 — Qualification intelligente (Phase 5)

- Briefing hebdomadaire **déterministe** d'abord : top par thème, nouveautés des outils, releases majeures, sources en erreur.
- Observations éditoriales (`editorial/observations/*.toml`) : chargement, validation (articles référencés existants), pages Tendances, historique via `observation_events`.
- `trait LlmProvider` + implémentations OpenAI-compatible (OpenAI, Ollama) et Anthropic.
- Tâches LLM : résumé FR, nature du contenu, thèmes suggérés, affirmations clés ; suggestions d'articles pour les observations (à valider à la main).
- Score v2 (facteurs LLM étiquetés, désactivables).

**Critères d'acceptation**
- Pipeline complet identique avec `provider = "none"` (test).
- Chaque sortie LLM affichée porte modèle + date + mention « interprétation automatique ».
- Rejouer sans changement d'entrée ni de prompt = 0 appel API (test avec provider simulé).
- Coût mensuel mesuré et documenté ; plafond par run respecté.
- Une observation avec un seul article support est automatiquement affichée « confiance faible ».

## M6 — Enrichissement (Phase 6)

- Comparatifs outils (`editorial/comparisons/`) : chaque cellule référence une source et une date ; affichage « vérifié le ».
- Dossiers thématiques.
- Tendances historiques : volume par thème et par mois (graphiques SVG générés à la compilation, sans JS lourd).
- Nouvelles sources par lots de 5, chacune avec sa fiche de limites documentées.
- HN via API Algolia ; Reddit seulement si les conditions d'API le permettent.

**Critères d'acceptation** : définis au démarrage de M6, selon le bilan de M5.

---

## Arbitrages nécessaires (à trancher avant M1)

| # | Question | Options | Recommandation |
|---|----------|---------|----------------|
| A1 | Hébergement | GitHub Pages / Netlify avec plafond de déploiements / Cloudflare Pages | GitHub Pages si dépôt public ; sinon Netlify plafonné à 3 déploiements par semaine (ADR-0004). |
| A2 | Visibilité du dépôt | Public / privé | Public : minutes illimitées, Pages gratuit, mais cron désactivé après 60 jours d'inactivité et données visibles. Si le site est public de toute façon, rien ne justifie un dépôt privé. |
| A3 | Persistance | JSONL sur branche `data` / `.db` committé / release asset | JSONL sur branche `data` (ADR-0002). |
| A4 | Observations | Éditoriales (manuelles) / automatiques | Éditoriales, avec suggestions LLM plus tard (ADR-0006). |
| A5 | Résumés FR sans LLM | Accepter l'extrait original au MVP / exiger un LLM dès M3 | Extrait original au MVP. |
| A6 | Accès SQLite | rusqlite / SQLx | rusqlite (ADR-0003). |
| A7 | Texte intégral | Non stocké / stocké localement non exporté / stocké | Non stocké (ADR-0007). |
| A8 | Provider LLM cible (M5) | Aucun / Ollama local / OpenAI / Anthropic, budget mensuel ? | À décider en M5. Budget à fixer (ex. 5 €/mois). |
| A9 | Fréquence de publication | Quotidienne / 3 par semaine / hebdomadaire | Dépend d'A1. |

---

## Arbitrages tranchés (2026-12-04)

- A1 : GitHub Pages (ADR-0004).
- A2 : dépôt public sur un compte personnel (`cblgn/ai-watcher`) ; le compte GitHub
  d'entreprise (Enterprise Managed User) ne peut créer aucun dépôt.
- A4 : observations éditoriales (ADR-0006 acceptée).
- A5 : extrait original au MVP, résumés FR en M5.
- A9 : collecte et publication quotidiennes, publication seulement si le site a changé.
- Reste ouvert : A3, A6, A7 (recommandations par défaut appliquées sauf objection), A8 (en M5).

---

## Bilans

### M1 — Socle (2026-12-04)

**Livré**
- Package unique `observatory` (lib + bin), Rust 1.100.1 épinglé, édition 2024.
- Configuration : `settings.toml`, `sources.toml` (6 sources de la Phase 2), `topics.toml`
  (19 thèmes). Champs inconnus et stratégies inconnues refusés au chargement ; validation
  exhaustive avec localisation (`sources[id].champ`), erreurs et avertissements séparés.
- CLI : `sources list|validate`, `db migrate|export|import`, `stats`. Logs `tracing` texte
  ou JSON sur stderr. Codes de sortie : 0, 1 (exécution), 2 (configuration).
- SQLite (rusqlite `bundled`, tables `STRICT`, clés étrangères actives, WAL) ; migrations
  embarquées suivies par `user_version`. Synchronisation config → base avec retrait doux.
- Export/import JSONL déterministe, partitionné par mois, import tout ou rien.
- 24 tests (unitaires, base, CLI de bout en bout) ; clippy `-D warnings` et rustfmt propres.
- CI GitHub : fmt, clippy, tests (sans cron).

**Critères d'acceptation** : tous atteints. Validation des cas demandés, migrations +
`integrity_check` + `foreign_key_check`, `import(export(db))` identique octet pour octet,
export idempotent.

**Écarts et constats**
- Anthropic Engineering : le sitemap ne permet pas d'isoler les billets (ils pointent
  vers `/research/...`), la source passe en `html_list` (ADR-0005 mise à jour).
- Format d'export plat (une table par fichier) plutôt qu'imbriqué (data-model.md mis à jour).
- Dépôt GitHub public `cblgn/ai-watcher` (le compte d'entreprise ne pouvait créer
  aucun dépôt). Le user-agent pointe dessus.

**Limites restantes**
- Aucune collecte : les sélecteurs `html_list` ne sont validés que syntaxiquement
  (non vides). Leur vérification sur des fixtures réelles se fera en M2b.
- `sources list` n'affiche pas encore l'état de collecte (dernière réussite, erreurs),
  qui n'existe qu'à partir de M2.
- Pas encore de branche `data` : à créer en M4.

### M2 — Collecte (2026-12-04)

**Livré**
- Client HTTP asynchrone (`src/collect/http.rs`, `src/collect/robots.rs`) : concurrence bornée, délai minimal par hôte, backoff exponentiel avec jitter, respect de `Retry-After`, requêtes conditionnelles `If-None-Match` / `If-Modified-Since` (304), lecture et respect de `robots.txt`, détection des sources bloquées (`blocked`), plafond de taille de réponse.
- Stratégies de collecte : `feed` (RSS/Atom/JSON Feed via `feed-rs`, filtrage par préfixe d'URL et mots-clés), `github_releases` (API REST avec regroupement des patchs et pré-versions), `html_list` (sélecteurs CSS validés dès `sources validate`, parsing de dates flexible), `sitemap` (parsing `<urlset>`, filtrage par préfixe, pagination `max_new_per_run`, extraction des métadonnées HTML).
- Normalisation, déduplication multi-niveaux (identifiant externe, URL canonique, empreinte de contenu, signalement des titres très proches sans fusion), versionnage sur changement d'empreinte, classification par règles avec preuves (`classify --explain`), score v1 versionné et `rescore`.
- Commande `crawl` (`--source`, `--all`, `--dry-run`, `--report`), isolation transactionnelle par source, statut de run (`ok` / `partial` / `failed`), alerte et passage en `degraded` quand une source `html_list` ou `sitemap` tombe à 0 entrée alors qu'elle en renvoyait précédemment.
- Affichage de l'état de collecte dans `sources list`.
- Fixtures enregistrées pour les 6 sources (Simon Willison, OpenAI Developers Codex, GitHub releases Claude Code et Codex, Anthropic Engineering, Claude Changelog) et suite de tests wiremock + intégration.

**Limites restantes**
- Les fixtures HTML d'Anthropic Engineering et Claude Changelog valident les sélecteurs configurés hors-ligne ; une revue manuelle sur une semaine de collecte réelle reste à faire une fois le pipeline planifié actif en M4.
- Pas encore de génération de site statique (M3).

### M3 — Site statique (2026-12-04)

**Livré**
- Commande `observatory build` (`src/site/mod.rs`) : génère `site/content/` de façon déterministe (`articles/YYYY/MM/<id>.md`, `_index.md`, `articles/_index.md`, `etat-sources/_index.md`, `recherche/_index.md`). Front matter TOML sérialisé sur une ligne via `toml::to_string`, extraits bornés à 600 caractères (ADR-0007).
- Projet Zola complet (`site/config.toml`, `site/templates/`, `site/static/style.css`, `site/static/search.js`) : flux chronologique paginé, pages article (URL d'origine, source, niveau de confiance, dates de publication et de collecte, provenance multi-sources, score décomposé), taxonomies (`topics`, `tools`, `sources`, `trust`), page « État des sources » (dernière réussite, erreurs, sources bloquées, limites), page recherche Pagefind.
- Distinction visuelle et libellé explicite « Signal communautaire » pour les sources `community`.
- CSS responsive sans framework, mode sombre via `prefers-color-scheme`, CSP par `<meta>` sans `'unsafe-inline'` sur `script-src`.
- Attributs Pagefind (`data-pagefind-body`, `data-pagefind-filter` sur thème, outil, source, confiance, mois).
- Vérification `zola build` (0.23.6) sans avertissement et `pagefind` (1.6.0), plus tests d'intégration (`tests/site.rs`, vérification structurelle et déterministe du front matter TOML sans dépendance `insta`).

**Limites restantes**
- Pas encore de workflow de publication automatisé (M4) ni de sections éditoriales / briefings (M5–M6).

### M4 — Automatisation (2026-12-04)

**Livré**
- Workflow `.github/workflows/pipeline.yml` : planification quotidienne (`17 5 * * *`) + déclenchement manuel (`workflow_dispatch` avec option `force_deploy`), concurrence stricte à 1 (`group: observatory`, `cancel-in-progress: false`), actions épinglées par SHA, binaires Zola 0.23.6 et Pagefind 1.6.0 vérifiés par SHA-256.
- Persistance sur branche dédiée `data` (initialisation orpheline automatique si absente), commit + push conditionnel (retry rebase ×3) uniquement en cas de diff JSONL, déploiement GitHub Pages conditionnel uniquement si les données ont changé (ou `force_deploy`).
- Résumé détaillé du run dans `$GITHUB_STEP_SUMMARY`.
- Documentation d'exploitation complète (`docs/operations.md`) : exécution locale, restauration depuis `data`, ajout de source, réactivation du cron après 60 jours, quotas et projection (< 2 % des plafonds gratuits).
- Test de restauration bout en bout (`restore_from_export_produces_byte_identical_site` dans `tests/site.rs`) : export → base neuve → import → build → site identique octet pour octet, et export idempotent sans diff.

**Limites restantes**
- La validation sur 14 jours consécutifs de runs automatiques ne peut être constatée qu'après fusion sur `main` et activation de GitHub Pages sur le dépôt.
- Le briefing hebdomadaire (`digest weekly`) sera branché dans `pipeline.yml` dès M5.

### M5 — Qualification intelligente (2026-12-04)

**Livré**
- Briefing hebdomadaire déterministe (`src/digest.rs`, `observatory digest weekly`) : top par thème, nouveautés des outils, releases majeures, sources en anomalie, échappement HTML/Markdown strict, rendu Zola (`/briefings/`), exécuté le lundi dans `pipeline.yml`.
- Observations éditoriales (`src/editorial.rs`, `observatory observations validate|sync`) : validation contre SQLite (thèmes et articles existants), synchronisation strictement idempotente, journalisation automatique des évolutions dans `observation_events`, rendu Zola (`/observations/`). Règle M5 appliquée : toute observation ayant ≤ 1 article support est automatiquement affichée « Confiance faible ».
- Abstraction LLM optionnelle (`src/llm/mod.rs`, `trait LlmProvider`, `observatory llm qualify`) : `provider = "none"` par défaut (pipeline strictement identique), implémentations `OpenAiCompatibleProvider` (OpenAI + Ollama) et `AnthropicProvider`, cache strict par `(target_type, target_id, task, prompt_version, model, input_hash)` (0 appel API au rejeu), plafonds par run (`max_articles_per_run`, `max_tokens_per_run`).
- Score v2 désactivable (`settings.llm.enable_score_v2`) ajoutant un facteur étiqueté `llm_nature` ; affichage sur le site avec modèle, date et mention explicite « Interprétation automatique ».
- Suites de tests `tests/digest_observations.rs` et `tests/llm.rs`.

**Limites restantes**
- Le coût mensuel réel dépendra du fournisseur et du modèle choisis lors de l'activation (par défaut `provider = "none"`, coût 0 €).
- Comparatifs, dossiers thématiques, graphiques SVG et HN Algolia restent pour M6.

### M6 — Enrichissement (2026-12-04)

**Livré**
- Stratégie `hn_algolia` (`src/collect/hn.rs`) : collecte de discussions Hacker News via l'API publique Algolia, filtrées par requête et score minimal (`min_points`, `max_hits`), validée par `sources validate`.
- Tendances historiques (`src/site/charts.rs`, `/tendances/`) : graphiques SVG générés à la compilation (volume mensuel et top 15 des thèmes), zéro JavaScript.
- Comparatifs outils (`editorial/comparisons/*.md`, `/comparatifs/`) avec affichage « Vérifié le » et sources, et dossiers thématiques (`editorial/dossiers/*.md`, `/dossiers/`) intégrés à `observatory build` et Zola.
- Politique de rétention (`src/store/gc.rs`, `observatory gc [--dry-run]`) : purge des `source_runs` au-delà de `source_runs_days` et des `llm_analyses` obsolètes de plus d'un an.
- Suite de tests `tests/m6.rs` + validation `zola build` (0 avertissement) et `pagefind`.

**Limites restantes**
- Reddit reste volontairement écarté tant que les conditions d'API ne sont pas adaptées (ADR-0005).
- L'ajout progressif de nouvelles sources par lots de 5 se fait par configuration TOML (`config/sources.toml`) au fil de l'exploitation.

---

## Améliorations post-M6 (backlog)

- **Filtrer les pré-versions sur `github_releases` (prioritaire)** : ajouter une option `include_prereleases` (défaut `false` ou configurable par source, notamment pour `github-codex-releases`) afin d'ignorer les pré-versions (`prerelease = true` et tags `-alpha.*`, `-beta.*`, `-rc.*`, ex. `codex 0.175.0-alpha.27`) et ne collecter que les releases stables.
- **Séparer les articles (blogs / news) des releases d'outils (prioritaire)** : ne plus mélanger les billets d'ingénierie / news (`post`, `discussion`) avec les releases et changelogs d'outils (`release`, `release_patch`, `changelog_entry`) dans le flux principal ; créer une vue/section dédiée aux releases & changelogs (`/releases/`) et garder l'accueil / `/articles/` centré sur les articles.
- **Tri par score (prioritaire)** : proposer un tri par score décroissant (ex. top articles récents sur l'accueil + onglet statique `Par score` / `Par date` sur `/articles/`) pour coller à l'objectif « 10 min par jour » (`docs/architecture.md`, C14).
- **Élargir la veille aux fournisseurs européens et chinois (prioritaire)** : ajouter un lot de sources vérifiées (`robots.txt`, flux ou releases) dans `config/sources.toml` et enrichir `config/topics.toml` — Europe (Mistral AI / Mistral Vibe, Hugging Face) et Chine (Qwen / Qwen Code, DeepSeek, Moonshot / Kimi, Zhipu / GLM).
- **Plateformes communautaires & praticiens de référence** :
  - Activer **Hacker News** (`hn_algolia`, déjà implémenté) et ajouter **Lobste.rs** (`feed` sur tag `ai`).
  - Ajouter **Dev.to** (`community`, ciblé par tags `mcp`/`claudecode`/`aiagents` avec filtre top hebdo pour limiter le bruit).
  - Explorer **Reddit** (`r/ClaudeAI`, `r/LocalLLaMA`, `r/codex`…) via OAuth + `top/week` si les conditions d'API le permettent.
  - Ajouter **Matt Pocock** (`aihero.dev` / blog / dépôts GitHub agents & skills) et autres praticiens de référence (ex. Latent Space, Pragmatic Engineer).
- **Veille de projets GitHub actifs / en vogue (prioritaire)** :
  - Stratégie `github_search` via l'API REST officielle (`api.github.com/search/repositories`) configurable en TOML (`query` sur les thèmes agents/skills/MCP, `min_stars`, `pushed_within_days`, `max_results`, étiqueté `community` / catégorie `project`).
  - Suivi de dépôts curatés (ex. `floorplan`, `superpowers`, `helderberto/agent-skills` et autres dépôts d'agents/skills) avec une vue dédiée (`/projets/`).
- **Refonte visuelle du site (non prioritaire)** : faire évoluer le design minimaliste actuel (`site/static/style.css`) vers une identité éditoriale plus marquée tout en restant sans framework JS lourd.





