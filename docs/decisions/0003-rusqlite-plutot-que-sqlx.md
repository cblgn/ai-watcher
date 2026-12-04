# ADR-0003 — rusqlite plutôt que SQLx

- Statut : proposé
- Date : 2026-12-04

## Problème

La spec suggère SQLx. Quel accès SQLite pour un outil batch, mono-écrivain, local et CI ?

## Options

1. **SQLx 0.9** : async, macros `query!` vérifiées à la compilation, migrations intégrées.
2. **rusqlite 0.43** (`bundled`) : synchrone, API proche de SQLite, très
   mature. Migrations via `rusqlite_migration` ou `PRAGMA user_version`.

## Analyse

| | SQLx | rusqlite |
|-|------|----------|
| Vérification SQL à la compilation | Oui, mais nécessite une base ou un cache `.sqlx` versionné, à régénérer à chaque changement de requête | Non (tests d'intégration sur base en mémoire) |
| Async | Oui, mais SQLite est synchrone en dessous (thread dédié) | Non ; inutile ici, les écritures sont groupées après le fetch |
| Fonctionnalités SQLite (STRICT, PRAGMA, backup, fonctions) | Partielles | Complètes |
| Dépendances / compilation | Plus lourdes | Légères ; `bundled` évite la dépendance système |
| Migrations | Intégrées | Crate dédiée ou 30 lignes |

L'async n'apporte rien : le réseau est async (tokio/reqwest), puis les résultats
sont écrits dans une transaction synchrone, source par source. La vérification
à la compilation est séduisante, mais son coût opérationnel (`cargo sqlx prepare`)
dépasse son bénéfice sur ~30 requêtes couvertes par des tests.

## Décision

rusqlite avec `bundled`. Les migrations SQL sont embarquées. Le choix entre
`rusqlite_migration` et un runner `user_version` maison se fera en M1, sur
critère de simplicité.

## Conséquences

- Les requêtes sont vérifiées par les tests d'intégration (base `:memory:`), pas par le compilateur.
- Aucun `DATABASE_URL` n'est requis pour compiler.
- Les appels DB depuis le contexte async passent par un point unique (fin de
  collecte) ou `spawn_blocking` si nécessaire.
