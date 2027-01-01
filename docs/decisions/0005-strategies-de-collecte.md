# ADR-0005 — Stratégies de collecte

- Statut : proposé
- Date : 2026-12-04

## Problème

Beaucoup de sources n'ont pas de flux. La spec demande d'ajouter des sources
sans modifier le code, de respecter les conditions d'utilisation et de ne pas
contourner les protections.

## Constat (vérifié le 2026-12-04)

- Flux disponibles : Simon Willison (Atom), OpenAI Developers (RSS global), GitHub releases (Atom).
- Pas de flux, d'ETag ni de Last-Modified : `claude.com/changelog`, `anthropic.com/engineering`.
  Leur `robots.txt` autorise l'accès.
- Constat M1 : la page Engineering renvoie vers des billets `/research/...`, que le
  sitemap ne distingue pas des autres publications. Les deux sources Anthropic passent
  donc en `html_list`, sur des attributs stables (`data-post`, `data-listing-row`),
  car les classes CSS sont hachées et changent à chaque build du site.

## Décision

Un ensemble **fermé** de stratégies, implémentées en code et paramétrées en TOML :

| Stratégie | Usage | Paramètres TOML |
|-----------|-------|-----------------|
| `feed` | RSS, Atom, JSON Feed | `url`, `include_categories`, `include_url_prefix`, `keywords` |
| `github_releases` | API REST des releases d'un dépôt (github.com interdit les `.atom` aux robots) | `repo`, `group_patch_releases` |
| `sitemap` | Sites sans flux avec sitemap | `sitemap_url`, `url_prefix`, `max_new_per_run` ; métadonnées via `og:title`, `article:published_time`, `<time>`, JSON-LD |
| `html_list` | Page listant des entrées | `item`, `title`, `link`, `date`, `date_format` (sélecteurs CSS) |
| `hn_algolia` (M6) | Hacker News | `query`, `min_points` |
| `x_account` ([ADR-0008](0008-comptes-x.md)) | Compte X, API officielle payante | `username`, `display_name`, `keywords`, `max_posts` |

Ordre de préférence : flux officiel > sitemap > html_list. Les sélecteurs
CSS sont les plus fragiles, d'où un test de fixture par source `html_list`.

Exemple (voir `config/sources.toml` pour les sources réelles) :

```toml
[[sources]]
id = "anthropic-changelog"
name = "Claude Changelog"
url = "https://claude.com/changelog"
type = "changelog_html"
category = "official"
trust_level = "primary"
priority = 1
enabled = true
topics = ["claude-code"]
update_frequency = "1d"
limits = "Pas de flux ni d'ETag ; extraction basée sur l'attribut data-post."
[sources.collection]
strategy = "html_list"
item = "article[data-post]"
title = "h2"
link = "h2 a[href]"
date = "span[class*='postDate']"
date_format = "%b %d, %Y"
```

Règles :
- `robots.txt` est respecté ; une URL interdite rend la source `blocked`.
- Il n'y a pas de navigateur headless, pas de contournement anti-bot, et un seul UA déclaré.
- Chaque source a une note `limits` (ce que le connecteur ne voit pas), affichée
  sur la page « État des sources ».

## Conséquences

- Ajouter une source avec une stratégie existante ne demande que du TOML.
  Une nouvelle stratégie demande du code, ce qui est assumé.
- Les sites rendus en JS sans sitemap ni flux (à vérifier au cas par cas :
  antigravity.google, cursor.com/changelog, opencode.ai) peuvent rester hors
  de portée. Leur couverture passera alors par leurs dépôts GitHub ou des sources secondaires.
