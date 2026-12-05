+++
title = "Dossier — Ingénierie du contexte pour agents de codage"
date = 2026-12-04
description = "Synthèse éditoriale sur la gestion du contexte, la compaction et les fichiers d'instructions."

[extra]
verified_at = "2026-12-04"
+++

## Principes observés

1. **Instructions concises** : privilégier des fichiers `CLAUDE.md` / `AGENTS.md` courts, ciblant les commandes de vérification et les pièges du dépôt plutôt qu'une documentation exhaustive.
2. **Récupération juste-à-temps** : charger uniquement les fichiers nécessaires à la tâche en cours plutôt que d'injecter tout le dépôt en amont.
3. **Compaction et état structuré** : résumer périodiquement les étapes validées pour préserver la fenêtre utile sur les tâches longues.
