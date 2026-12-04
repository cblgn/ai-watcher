# ADR-0006 — Observations éditoriales, assistées par l'outil

- Statut : **accepté** (2026-12-04)
- Date : 2026-12-04

## Problème

Les observations (tendances, évolutions de pratiques) sont le cœur de valeur
du projet. Qui les produit ?

## Options

1. **Automatique, par règles** : volume par thème et par mois. Mesure du bruit, pas des pratiques.
2. **Automatique, par LLM** : formulations plausibles, mais non vérifiables, avec
   risque d'inventer des tendances. Contraire à « ne jamais conclure sur un seul article ».
3. **Éditoriales** : vous rédigez chaque observation dans `editorial/observations/<id>.toml`
   et la liez à des articles (`supports` / `contradicts` / `context`). L'outil
   valide, historise, calcule `first_seen_at` / `last_seen_at`, et affiche la confiance.
4. Option 3, enrichie plus tard (M5) de **suggestions** d'articles et
   d'observations candidates, produites par règles ou LLM, à accepter manuellement.

## Décision

Option 4. L'humain décide ; l'outil fournit les preuves et la mémoire.

```toml
id = "agents-md-shrinking"
title = "Les fichiers AGENTS.md raccourcissent"
topic = "context-engineering"
status = "emerging"
confidence = "low"
maturity = "early"
description = """..."""
[[evidence]]
article = "a_3f9c2e81d04b7a16"
stance = "supports"
note = "Recommande < 100 lignes"
```

Garde-fous automatiques :
- Moins de 2 sources indépendantes en `supports` : la confiance affichée est plafonnée à `low`.
- Un article `community` seul ne peut pas porter une observation `confirmed`.
- Un changement de statut ou de confiance dans le fichier crée un `observation_events`
  (diff avec la version précédente en base).

## Conséquences

- Le contenu « Tendances » dépend de votre temps de curation ; c'est assumé.
- Les comparatifs et dossiers suivent le même principe (`editorial/`), avec
  des références datées vers les articles.
