# ADR-0007 — Pas de stockage du texte intégral

- Statut : proposé — **arbitrage requis (A7)**
- Date : 2026-12-04

## Problème

Faut-il stocker le contenu complet des articles collectés ?

## Options

1. Stocker et publier le texte intégral.
2. Stocker le texte intégral localement sans le publier ni l'exporter.
3. **Ne stocker que** les métadonnées, un extrait court (≤ 600 caractères) et une empreinte SHA-256.

## Analyse

- Republier le texte intégral pose un problème de droit d'auteur et de conditions d'utilisation : option 1 exclue.
- Option 2 : sur des runners éphémères, une donnée non exportée est perdue à
  chaque run. Elle n'a donc d'intérêt qu'en local.
- La détection de changement fonctionne avec l'empreinte seule.
- La classification par règles s'exécute pendant la collecte, quand le texte est en mémoire.
- Les traitements LLM (M5) peuvent re-télécharger la page à la demande, et leur
  résultat est mis en cache par `input_hash`.

## Décision

Option 3 pour le MVP. Le site affiche l'extrait et renvoie systématiquement à l'original.

## Conséquences

- Un article supprimé à la source n'est plus analysable ; on garde métadonnées, extrait et analyses passées.
- Pas de « diff de contenu » entre versions, seulement la détection d'un changement et l'évolution du titre et de l'extrait.
- On réévaluera en M5 si les re-téléchargements pour le LLM s'avèrent problématiques.
