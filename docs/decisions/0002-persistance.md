# ADR-0002 — Persistance entre runners GitHub Actions éphémères

- Statut : proposé
- Date : 2026-12-04

## Problème

Chaque run GitHub Actions démarre sur une machine vierge. La base SQLite doit
survivre entre les runs, sans service payant ni backend permanent, avec un
historique et une restauration possibles.

## Options

1. **Cache GitHub Actions** : éviction après 7 jours sans accès et quota de
   taille par dépôt ; non garanti. **Rejeté** comme stockage durable (exclu par la spec).
2. **Fichier `.db` committé dans git** : simple, mais chaque commit stocke un blob
   binaire complet (≈ taille de la base × nombre de runs) ; diffs illisibles ;
   fusion impossible.
3. **Export texte JSONL déterministe committé sur une branche `data`**, base
   SQLite reconstruite à chaque run.
4. **Asset d'une GitHub Release** remplacé à chaque run : pas d'historique, API
   plus complexe, risque d'écrasement.
5. **Stockage externe gratuit** (S3-compatible, Turso, etc.) : dépendance et
   secret supplémentaires, contraire à la simplicité visée.
6. **Artifacts Actions** : rétention limitée (90 jours max). Rejeté.

## Analyse

| | `.db` dans git | JSONL dans git | Release asset |
|-|----------------|----------------|---------------|
| Durabilité | Oui | Oui | Oui |
| Historique / audit | Binaire, inexploitable | Diffs lisibles | Non |
| Croissance du dépôt | Forte | Faible (deltas texte) | Nulle |
| Code supplémentaire | Aucun | export/import (~300 lignes) | Appel API |
| Évolution de schéma | Migrations SQL | Migrations + version de format | Migrations |

## Décision

Option 3.

- Branche orpheline `data` contenant uniquement `data/` (voir data-model.md).
  On garde `main` pour le code : les commits de données ne polluent pas
  l'historique et ne déclenchent pas les builds liés à `main`.
- Sérialisation déterministe : un run sans nouveauté ne produit aucun diff, donc aucun commit.
- Écrivain unique : le workflow, avec `concurrency: observatory` sans
  annulation. Push avec 3 tentatives de `pull --rebase` (les conflits sont
  impossibles en pratique, puisque personne d'autre n'écrit).
- En local : `observatory db import <clone de data>` pour travailler sur des
  données réelles. Une base locale peut diverger ; elle n'est jamais poussée.

## Conséquences

- L'export JSONL devient un **format public interne** : toute évolution du
  schéma doit maintenir `import` compatible N-1 (test obligatoire).
- Restauration = `git checkout <commit>` de la branche `data`, puis rebuild.
- Si le volume devenait gênant (> ~100 Mo), on pourra compacter l'historique de
  `data` ; l'impact est faible, car le site est reconstruit depuis l'état courant.
- La branche `data` n'est **pas** un fichier SQLite. Pour consulter les données
  en SQL, il faut lancer `observatory db import`.
