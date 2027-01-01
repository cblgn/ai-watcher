# Architecture — Agentic Engineering Observatory

Statut : **proposition Phase 0, en attente de validation**. Date : 2026-12-04.

Ce document couvre l'analyse critique de la spécification, l'architecture cible,
la persistance sur runners éphémères, la stratégie de publication et les risques.
Le schéma de données est dans [data-model.md](./data-model.md), le plan dans
[roadmap.md](./roadmap.md), les décisions dans [decisions/](./decisions/).

---

## 1. Analyse critique de la spécification

La vision est bonne : un observatoire des pratiques plutôt qu'un agrégateur.
La spécification est cependant trop large pour un outil personnel, et plusieurs
exigences se contredisent ou ont un coût caché. Les principaux points :

| # | Point | Problème | Proposition |
|---|-------|----------|-------------|
| C1 | **Déploiement quotidien sur Netlify Free** | Le plan Free (crédits, depuis sept. 2025) donne 300 crédits/mois ; un déploiement de production coûte 15 crédits. 30 déploiements/mois = 450 crédits → **tous les sites du compte sont mis en pause**. | Découpler collecte (quotidienne) et publication (plafonnée), ou héberger sur GitHub Pages. Voir [ADR-0004](./decisions/0004-hebergement-et-budget-de-deploiement.md). |
| C2 | **Résumés en français vs « pas de LLM obligatoire »** | Sans LLM, on ne peut pas produire de résumé français d'un article anglais. | Sans LLM : extrait original (langue source) clairement étiqueté. Le résumé FR est un enrichissement Phase 5. |
| C3 | **Observations, comparatifs, dossiers** | Ce sont des contenus **éditoriaux**. Aucune règle déterministe ne détecte de façon fiable « la réduction de taille des AGENTS.md ». Un LLM peut suggérer, pas conclure. | Observations, comparatifs et dossiers sont **rédigés par vous** dans des fichiers versionnés, avec liens vers les articles. L'outil fournit les preuves, l'historique, et plus tard des suggestions LLM. [ADR-0006](./decisions/0006-observations-curees.md). |
| C4 | **Persistance sur runners éphémères** | Le cache Actions n'est pas durable (éviction 7 jours / quota). Committer un fichier SQLite binaire chaque jour fait gonfler le dépôt (chaque version est un blob complet). | Export texte JSONL déterministe sur une branche `data`, SQLite reconstruite à chaque exécution. [ADR-0002](./decisions/0002-persistance.md). |
| C5 | **Stockage du contenu complet** | Risque juridique (republication) et volume. La spec demande déjà d'éviter la duplication. | On stocke métadonnées + extrait court + empreinte. Le texte intégral n'est jamais publié et n'est pas persisté au MVP. [ADR-0007](./decisions/0007-pas-de-texte-integral.md). |
| C6 | **6 crates** | Une crate par couche multiplie Cargo.toml, visibilités et temps de compilation sans bénéfice pour un seul binaire. | Un seul package (lib + bin) avec modules. [ADR-0001](./decisions/0001-monolithe-une-crate.md). |
| C7 | **SQLx** | SQLx est async et ses macros vérifiées à la compilation exigent une base ou un cache `.sqlx` en CI. Pour un seul écrivain local, c'est un coût sans gain. | `rusqlite` (bundled) + migrations SQL embarquées. [ADR-0003](./decisions/0003-rusqlite-plutot-que-sqlx.md). |
| C8 | **Sources sans RSS** | Anthropic Changelog et Anthropic Engineering n'ont ni flux, ni ETag, ni Last-Modified (vérifié). Plusieurs autres sites sont rendus en JS ou protégés (openai.com, antigravity.google, Reddit). | Stratégie « sitemap + métadonnées de page » générique et configurable ; sélecteurs CSS en dernier recours ; sources protégées exclues et documentées. [ADR-0005](./decisions/0005-strategies-de-collecte.md). |
| C9 | **Pipeline en 10 étapes « indépendantes »** | Si « indépendant » signifie jobs séparés, c'est de l'orchestration distribuée inutile. | Étapes = fonctions pures testables isolément, enchaînées dans un seul processus. |
| C10 | **Plusieurs workflows (collecte, qualification, build, publication)** | Ils doivent partager l'état SQLite ; les séparer impose des artefacts intermédiaires et des conflits d'écriture. | Un seul workflow séquentiel, `concurrency` à 1. |
| C11 | **Score « impact », « maturité »** | Non mesurables de façon déterministe. | Score initial sur des critères objectifs (confiance, priorité, thèmes, type de contenu, confirmation multi-sources). Impact et maturité viennent plus tard (manuel ou LLM étiqueté). |
| C12 | **Similarité de titres** | Fortes collisions sur les releases (« v2.1.3 », « Changelog »). | Sert uniquement à **signaler** un doublon probable, jamais à fusionner automatiquement. |
| C13 | **Communautés (Reddit, HN)** | API Reddit : OAuth et conditions d'usage restrictives ; volume énorme et bruité. | Reportées en Phase 6. HN via l'API Algolia publique, filtrée par mots-clés et score. Reddit seulement si les conditions le permettent. |
| C14 | **Coût humain** | Le vrai goulot n'est pas technique : c'est le temps de lecture et de curation. | Concevoir pour 10 minutes par jour : flux trié par score, briefing hebdomadaire, observations éditées rarement. |

Ce qui est **bien posé** et à conserver : trust levels, provenance multi-sources,
traçabilité LLM, score explicable, fonctionnement dégradé, sources en configuration.

---

## 2. Vue d'ensemble

```
config/sources.toml ─┐
                     ▼
  ┌───────────── observatory (un binaire Rust) ─────────────┐
  │ crawl : fetch (async, par source) → extract → normalize │
  │         → dedup → classify (règles) → score → store     │
  │ classify / digest / (llm, phase 5)                      │
  │ export / import  ◄──► data/*.jsonl  (branche git `data`)│
  │ build : SQLite → site/content/*.md                      │
  └──────────────────────────┬──────────────────────────────┘
                             ▼
                zola build → pagefind → public/  → hébergeur statique
```

Un seul processus, un seul écrivain. SQLite est la base **de travail** ;
les fichiers JSONL versionnés sont la base **de référence durable**.

## 3. Organisation du dépôt

```
agentic-observatory/
├── Cargo.toml                # un package : lib + bin `observatory`
├── rust-toolchain.toml       # toolchain épinglée
├── config/
│   ├── settings.toml         # timeouts, user-agent, rétention, scoring
│   ├── sources.toml          # sources (ou config/sources/*.toml si la liste grossit)
│   └── topics.toml           # taxonomie contrôlée + règles de classification
├── editorial/                # contenu rédigé à la main (ADR-0006)
│   ├── observations/*.toml
│   ├── comparisons/*.md
│   └── dossiers/*.md
├── migrations/               # 0001_init.sql, ... (embarquées dans le binaire)
├── src/
│   ├── main.rs               # point d'entrée, init tracing
│   ├── cli.rs                # clap
│   ├── config.rs             # chargement + validation TOML
│   ├── domain/               # types purs : Article, Source, Topic, Score, Observation
│   ├── collect/              # http.rs (client, retry, conditionnel), feed.rs,
│   │                         # github.rs, sitemap.rs, html.rs
│   ├── pipeline/             # normalize.rs, dedup.rs, classify.rs, score.rs, crawl.rs
│   ├── store/                # db.rs, migrations, requêtes, export.rs / import.rs (JSONL)
│   ├── site/                 # génération du contenu Zola
│   ├── digest.rs
│   └── llm/                  # Phase 5 uniquement
├── tests/                    # tests d'intégration (wiremock, fixtures)
├── fixtures/                 # réponses HTTP réelles enregistrées
├── site/                     # projet Zola (templates, sass, static) ; content/ généré, ignoré par git
├── .github/workflows/pipeline.yml
├── netlify.toml              # si Netlify retenu
└── docs/
```

Séparation demandée par la spec, sans hexagonal artificiel :

| Couche | Module | Règle |
|--------|--------|-------|
| Domaine | `domain/` | Pas d'I/O, pas de dépendance à reqwest/rusqlite. |
| Cas d'utilisation | `pipeline/`, `digest.rs`, `site/` | Orchestrent ; reçoivent des données, pas des clients. |
| Infrastructure | `store/`, `collect/http.rs` | I/O. |
| Adaptateurs de sources | `collect/*` | Un fichier par stratégie de collecte. |
| CLI | `cli.rs`, `main.rs` | Aucune logique métier. |

**Abstractions retenues, et pourquoi :**

- Stratégies de collecte : `enum CollectionStrategy` + `match`. Le nombre de
  stratégies est fermé et connu ; un trait objet n'apporte rien.
- Providers LLM (Phase 5) : un `trait LlmProvider` justifié par plusieurs
  implémentations réelles. Deux suffisent : *OpenAI-compatible* (couvre OpenAI
  **et** Ollama, qui expose cette API) et *Anthropic*.
- Pas de trait « Repository » : un seul backend (SQLite). Les tests utilisent
  une base SQLite en mémoire.

## 4. Pipeline de collecte

1. **Planification** : sélection des sources `enabled` dont `update_frequency`
   est échue (ou `--source`, `--all`).
2. **Fetch** (async, `tokio` + `reqwest`) : concurrence globale bornée
   (sémaphore, ex. 4), **une requête à la fois par hôte** avec délai minimal
   configurable. Timeout par source. Retry avec backoff exponentiel + jitter sur
   erreurs réseau, 429 et 5xx uniquement ; respect de `Retry-After`. Requêtes
   conditionnelles `If-None-Match` / `If-Modified-Since` ; `304` = « rien de
   nouveau », pas une erreur. User-Agent explicite avec URL de contact.
3. **Extraction** par stratégie → `RawItem` (url, external_id, titre, dates,
   extrait, auteur).
4. **Normalisation** : URL canonique (schéma https, hôte en minuscules,
   suppression fragment, `utm_*`, `ref`, slash final ; `<link rel=canonical>`
   si disponible), dates UTC RFC 3339, texte nettoyé, extrait tronqué.
5. **Déduplication** (dans cet ordre) : `(source_id, external_id)` →
   URL canonique → empreinte du contenu (SHA-256 du texte normalisé) → titre
   similaire (**signalement seulement**). Une même URL vue depuis plusieurs
   sources crée des *sightings* supplémentaires, jamais un nouvel article.
6. **Versionnage** : nouvelle `article_version` seulement si l'empreinte change.
7. **Classification déterministe** : règles par thème dans `topics.toml`
   (mots-clés avec frontières de mots, motifs d'URL, thèmes par défaut de la
   source). Chaque affectation enregistre la règle déclenchée.
8. **Score** : voir §6.
9. **Écriture** : une transaction par source. Une source en échec écrit son
   statut, ne bloque pas les autres, et n'empêche pas la publication.
10. **Bilan** : `collection_runs` + `source_runs`, affiché en fin de commande
    et écrit en JSON (`--report path`).

`--dry-run` exécute tout sauf l'écriture en base (fetch réel, ou `--offline`
avec fixtures).

Erreurs : `thiserror` dans la bibliothèque (erreurs typées par étape),
`anyhow` uniquement dans `main`/`cli`. Pas de `unwrap` hors tests.

## 5. Stratégies de collecte et sources Phase 2

Vérification faite le 2026-12-04 :

| Source | Accès constaté | Stratégie | Remarques |
|--------|----------------|-----------|-----------|
| Simon Willison | Atom `/atom/everything/`, `Last-Modified` | `feed` | Très prolifique et hors sujet par moments → filtre par thèmes. |
| OpenAI Codex Blog | RSS global `developers.openai.com/rss.xml` (129 items, ETag + Last-Modified) | `feed` + filtre | Pas de flux dédié Codex : filtrer par catégorie/chemin. |
| GitHub Releases (claude-code, codex) | `releases.atom` existe, mais **`github.com/robots.txt` interdit `/*.atom$`** (constaté en M2-1) | `github_releases` (API REST `api.github.com/repos/{repo}/releases`) | Releases quasi quotidiennes → regrouper les patchs, score faible. API : ETag, 60 req/h sans jeton ; `GITHUB_TOKEN` (variable d'environnement, fourni par Actions) envoyé à `api.github.com` uniquement. |
| Anthropic Changelog (`claude.com/changelog`) | HTML 700 Ko, pas de flux, pas d'ETag/Last-Modified, robots : Allow | `html_list` (sélecteurs) | Une seule page, entrées en `<article>`/`<h2>`. Fragile : test de fixture + alerte si 0 item. |
| Anthropic Engineering | HTML, pas de flux ni ETag, `<time>` présents. Les billets pointent vers `/research/...` : le sitemap ne permet pas de les isoler | `html_list` (`article[data-listing-row]`) | Constaté en M1 ; la stratégie sitemap initialement prévue ne fonctionne pas. |

Stratégies prévues : `feed` (RSS/Atom/JSON Feed via feed-rs), `github_releases`,
`sitemap`, `html_list` (sélecteurs CSS déclarés en TOML), puis `hn_algolia`
(Phase 6), `github_search` et `x_account` (ADR-0008). Ajouter une source utilisant une stratégie existante = modifier un
fichier TOML ; ajouter une **stratégie** = du code. C'est la limite honnête de
« sans modification du code ».

Règles de respect : `robots.txt` lu et respecté, pas de contournement
anti-bot (pas de navigateur headless, pas de rotation d'IP ni d'UA). Une
source bloquée est marquée `blocked` avec la raison, et non contournée.

## 6. Score de pertinence

Score sur 100, **décomposé et stocké** (`score_details` JSON), affiché au survol :

| Facteur | Poids indicatif | Source |
|---------|-----------------|--------|
| Niveau de confiance (primary / secondary / community) | 30 / 20 / 8 | config |
| Priorité de la source (1–3) | 0–15 | config |
| Pertinence thématique (nombre et poids des thèmes « cœur ») | 0–30 | règles |
| Type de contenu (article d'ingénierie > release mineure > patch) | 0–15 | extraction |
| Confirmation multi-sources (sightings indépendants) | 0–10, plafonné | dédup |

Exclus volontairement : nombre de réactions, étoiles, points HN (au mieux
un signal faible, plafonné, en Phase 6). La récence sert au tri, pas au score.
Barème v1 implémenté en M2-3 (`src/pipeline/score.rs`) : les poids sont des constantes
versionnées (`scoring_version`) plutôt qu'un réglage de `settings.toml`, pour qu'un score
stocké reste interprétable. Changer les poids = incrémenter la version et lancer
`observatory rescore`. Le détail est consultable par `observatory classify --explain <id>`.

Classification v1 : mots entiers insensibles à la casse, sauf mot-clé avec majuscule
(sensible à la casse). Les thèmes d'une source s'appliquent à tous ses articles ; une
source généraliste n'en déclare aucun. Le texte complet n'étant pas stocké, `classify`
ne reclasse qu'à partir du titre, du dernier extrait et de l'URL, et n'ôte aucun thème.

## 7. Persistance sur GitHub Actions (résumé de l'ADR-0002)

- **Référence durable** : export JSONL déterministe (une ligne par entité, trié
  par id, champs ordonnés) dans `data/`, sur une **branche git `data` dédiée**.
  Articles partitionnés par mois (`data/articles/2026-12.jsonl`).
- **À chaque exécution** : checkout de `data` → `observatory db import` dans une
  SQLite neuve → pipeline → `observatory db export` → commit si diff → push.
- **Un seul écrivain** : le workflow (`concurrency: observatory`, pas
  d'annulation). En local, on importe la branche `data` pour lire et expérimenter ;
  on ne pousse pas vers `data` à la main.
- **Cache Actions** : uniquement pour `target/` et le registre Cargo.
- Pourquoi pas le fichier `.db` dans git : chaque commit stocke un blob complet
  (~N Mo × 365 par an) et les diffs sont illisibles. Le JSONL se compresse bien
  et l'historique git devient un audit lisible (« quand cet article a-t-il changé ? »).
- Volume estimé : quelques dizaines d'articles par jour, extrait ≤ 600 caractères →
  ordre de 10–20 Mo de JSONL par an avant compression git. Acceptable.
- Coût : un module `export/import` (~300 lignes) et un test d'aller-retour obligatoire.

## 8. Génération et publication du site

1. `observatory build` lit SQLite + `editorial/` et écrit `site/content/` :
   - `articles/YYYY/MM/<id>.md` avec front matter TOML (titre, date,
     `[taxonomies]` topics/tools/sources/trust, `[extra]` url d'origine,
     score, score_details, extrait, provenance) ;
   - `briefings/`, `observations/`, `comparatifs/`, `dossiers/`.
   Le contenu généré n'est pas versionné dans `main`.
2. `zola build` (version épinglée, binaire téléchargé avec vérification de
   somme de contrôle). Templates sobres, sans framework JS, CSS unique.
3. `pagefind --site public` : index statique. Filtres via
   `data-pagefind-filter` (thème, outil, source, confiance, mois). Pagefind ne
   fait pas de filtre par intervalle de dates : le filtre temporel est par
   **mois/année**. C'est une limite acceptée.
4. Publication (ADR-0004) : **GitHub Pages** via `actions/deploy-pages`, seulement si
   `public/` a changé. Pas de headers HTTP personnalisés : CSP par `<meta>`.
   Netlify plafonné reste l'option de repli.

Le site affiche systématiquement : source, niveau de confiance, date de
publication, date de collecte, lien original, et l'étiquette « interprétation
automatique (modèle X, date Y) » sur tout contenu LLM.

## 9. Workflow GitHub Actions (cible Phase 4)

```yaml
on:
  schedule: [{ cron: "17 5 * * *" }]   # éviter l'heure pile (retards fréquents)
  workflow_dispatch: {}
concurrency: { group: observatory, cancel-in-progress: false }
permissions: { contents: write }       # + pages: write / id-token: write pour la publication
jobs:
  pipeline:
    timeout-minutes: 30
    steps:
      - checkout main ; checkout branche data dans ./data
      - toolchain (rust-toolchain.toml) + Swatinem/rust-cache
      - cargo build --release --locked
      - observatory db import data/
      - observatory crawl --all --report run.json
      - observatory digest weekly   # le lundi uniquement
      - observatory db export data/ ; commit + push si diff (retry rebase x3)
      - observatory build ; zola build ; pagefind
      - deploy (si la politique de publication l'autorise)
      - résumé du run dans $GITHUB_STEP_SUMMARY
```

Contraintes connues :
- Les crons démarrent en retard aux heures chargées ; certains runs peuvent être sautés.
- Dépôt public : workflows planifiés **désactivés après 60 jours sans activité**.
  Il n'est pas documenté que les commits du bot sur `data` comptent comme activité.
  Il faut donc une vérification (badge et alerte) et une réactivation manuelle documentée.
- Dépôt privé : 2 000 minutes/mois en gratuit ; un run ≈ 3–6 min avec cache,
  plus au premier build → ~150 min/mois, largement dans la limite.

## 10. LLM (Phase 5, optionnel)

- `trait LlmProvider` ; config `llm.provider = "none" | "openai_compatible" | "anthropic"`.
- Tâches versionnées (`prompt_version`) : résumé FR, thèmes suggérés, nature du
  contenu (annonce / expérimentation / retour d'expérience / opinion),
  affirmations clés.
- Chaque résultat est stocké dans `llm_analyses` avec provider, modèle, version du prompt,
  hash d'entrée, tokens et date. Il est rejoué uniquement si l'entrée ou le prompt change.
- Budget plafonné par run (nombre d'articles et tokens). Sans clé API, l'étape
  est sautée et signalée dans le bilan, sans échec.
- Le texte intégral nécessaire est re-téléchargé à la volée (ADR-0007).

## 11. Dépendances (versions vérifiées le 2026-12-04)

| Besoin | Choix | Version | Commentaire |
|--------|-------|---------|-------------|
| Runtime async | tokio | 1.54 | Feature set minimal (`rt-multi-thread`, `macros`, `time`). |
| HTTP | reqwest | 0.13 | rustls ; gzip/brotli. |
| Retry | maison (~40 lignes) ou backon 1.7 | — | `backoff` 0.4 est abandonné (2021) : exclu. |
| RSS/Atom | feed-rs | 3.1 | Maintenu (nov. 2026). |
| HTML | scraper | 0.29 | Extraction et texte des contenus de flux. Tire des crates MPL-2.0 (cssparser, selectors) : autorisées dans `deny.toml`. |
| Sérialisation | serde 1.0, serde_json | — | |
| Config | toml | 1.2 | |
| SQLite | rusqlite (`bundled`) | 0.43 | ADR-0003. |
| Migrations | runner `PRAGMA user_version` maison (~30 lignes) | — | Retenu en M1 : aucune dépendance supplémentaire. |
| CLI | clap (derive) | 4.6 | |
| Logs | tracing 0.1 + tracing-subscriber 0.3 | — | Format JSON en CI, lisible en local. |
| Erreurs | thiserror 2, anyhow 1 | — | |
| Dates | jiff | 1.1 | `chrono` déclaré non maintenu (RUSTSEC-2026-0543, détecté par cargo-deny) ; feed-rs 3.1 utilise jiff. |
| Hash | sha2 | 0.11 | |
| URL | url | 2.5 | |
| Tests | tempfile 3 (wiremock 0.6 et insta 1.49 à partir de M2/M3) | — | Les tests CLI lancent directement le binaire (`CARGO_BIN_EXE_*`), sans assert_cmd. |
| Site | Zola | 0.23.6 | Binaire épinglé. |
| Recherche | Pagefind | 1.6.0 | Binaire épinglé. |
| Rust | stable | 1.100.1 | Épinglé via `rust-toolchain.toml`. |

Écartés : `governor` (un délai par hôte suffit), `reqwest-middleware/retry`
(couche en plus pour 40 lignes de code), `readability` (non maintenu depuis
2023), `strsim` (non nécessaire tant que la similarité de titres n'est qu'un signal ;
un Jaccard sur tokens suffit), `minijinja` (Zola fait le templating).

## 12. Risques techniques

| Risque | Prob. | Impact | Mitigation |
|--------|-------|--------|------------|
| Dépassement du quota Netlify → site en pause | Élevée si déploiement quotidien | Élevé | ADR-0004 : GitHub Pages (pas de quota par déploiement). |
| Scrapers HTML cassés silencieusement (refonte du site) | Élevée | Moyen | Alerte si 0 item ou chute brutale ; fixtures ; `sources validate --live`. |
| Sites qui bloquent les bots (Cloudflare, Reddit) | Élevée | Moyen | Pas de contournement ; source marquée `blocked` ; alternatives (flux officiels, GitHub). |
| Bruit des releases (claude-code ≈ quotidien) | Certaine | Moyen | Regroupement des patchs, score faible, vue dédiée. |
| Workflow planifié désactivé (60 jours) | Moyenne (public) | Élevé | Vérification de fraîcheur affichée sur le site + procédure documentée. |
| Corruption ou divergence de l'export JSONL | Faible | Élevé | Test d'aller-retour, écriture atomique, historique git = restauration. |
| Dérive de la taxonomie (règles trop larges) | Moyenne | Moyen | Règles testées sur fixtures ; `classify --explain <id>`. |
| Coûts LLM non maîtrisés | Faible (optionnel) | Moyen | Plafond par run, cache par hash d'entrée, `none` par défaut. |
| Temps de compilation en CI | Moyenne | Faible | rust-cache, profil release `codegen-units=16` pour la CI. |
| Chevauchement de commits sur `data` | Faible | Moyen | Concurrence 1 + écrivain unique + push avec retry rebase. |
