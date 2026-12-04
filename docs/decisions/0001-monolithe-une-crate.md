# ADR-0001 — Monolithe en une seule crate

- Statut : proposé
- Date : 2026-12-04

## Problème

La spec suggère un workspace de 6 crates (domain, application, infrastructure,
collectors, llm, cli). Faut-il découper dès le départ ?

## Options

1. **Workspace multi-crates** comme suggéré.
2. **Un package unique** (lib + bin) avec des modules par couche.
3. Package unique au départ, puis extraction ciblée si un besoin apparaît.

## Analyse

| | Multi-crates | Package unique |
|-|--------------|----------------|
| Frontières imposées par le compilateur | Oui | Non (convention + revue) |
| Coût de maintenance | 6 Cargo.toml, versions, `pub` inter-crates, features | Minimal |
| Temps de compilation | Parallélisme meilleur sur gros code ; ici code < 10 kLOC | Suffisant |
| Refactoring | Coûteux (déplacer des types entre crates) | Trivial |

Le seul bénéfice réel du multi-crates (frontières garanties) ne justifie pas le coût
pour un projet personnel d'un seul binaire.

## Décision

Option 3 : un package `observatory` (lib `src/lib.rs` + bin `src/main.rs`),
modules `domain`, `collect`, `pipeline`, `store`, `site`, `llm`, `cli`.
Règle : `domain` n'importe ni `reqwest` ni `rusqlite`.

## Conséquences

- Démarrage rapide, refactorings faciles.
- Candidats possibles à une extraction future : `llm` (si ses dépendances pèsent
  sur la compilation) et `collect` (si réutilisé ailleurs).
