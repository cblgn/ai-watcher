# ADR-0008 — Suivre des comptes X

- Statut : proposé
- Date : 2027-01-01

## Problème

Les développeurs des principaux laboratoires annoncent et expliquent beaucoup de choses sur X,
qui n'offre ni flux RSS ni lecture automatisée gratuite.

## Constat (documentation de X consultée le 2027-01-01)

- [Tarif à l'usage](https://docs.x.com/x-api/getting-started/pricing) : 0,005 $ par post lu,
  0,010 $ par profil ; un même post relu le même jour (UTC) n'est pas refacturé.
- La collecte hors API est [interdite](https://docs.x.com/developer-guidelines), ce qui écarte
  Nitter, RSSHub et la lecture des pages.
- [Redistribution](https://docs.x.com/developer-terms/policy) : en règle générale, seuls les
  identifiants de posts peuvent être distribués, et un post stocké doit suivre les suppressions.
  Or la branche `data` est publique et garde tout son historique.

## Options

1. **API officielle, liens seuls** : auteur, date, thèmes et lien.
2. API officielle, texte affiché : relire chaque jour les posts montrés, donc les repayer, et
   garder leur texte hors de `data`.
3. Service tiers de flux : un intermédiaire payant de plus, aux conditions moins claires.

## Décision

Option 1, avec une stratégie `x_account` par compte.

- La recherche récente (`/2/tweets/search/recent`) filtre réponses, reposts et mots-clés
  **avant** facturation, et repart de la dernière collecte réussie (7 jours au plus).
- Le texte sert à classer puis est jeté ; seule son empreinte est conservée.
- Le jeton n'est envoyé qu'à `https://api.x.com`. Sans lui, aucune requête n'est faite.
- `robots.txt` n'est pas appliqué à `api.x.com` : il vise les robots d'indexation, alors que
  l'accès est ici authentifié et régi par un contrat. C'est la seule exception à l'ADR-0005.

## Conséquences

- C'est la première source payante du projet ; le plafond de dépense se règle chez X.
- Il faut ouvrir le post pour le lire. L'option 2 reste possible ensuite.
- Au-delà de `max_posts` entre deux collectes, les posts les plus anciens sont perdus.
- Un post supprimé laisse un lien mort.
- L'API n'a pas été interrogée en réel avant la première activation : le format suit la
  spécification OpenAPI publiée par X.
