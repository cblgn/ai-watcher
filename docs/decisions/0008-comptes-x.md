# ADR-0008 — Suivre des comptes X

- Statut : proposé
- Date : 2027-01-01

## Problème

Les développeurs des principaux laboratoires annoncent beaucoup de choses sur X, qui n'offre
pas de flux RSS. Le suivi doit être gratuit.

## Options (vérifiées le 2027-01-01)

1. **API officielle** : [0,005 $ par post lu](https://docs.x.com/x-api/getting-started/pricing).
   Écartée : payante.
2. **Lire X avec un compte** (twscrape, twikit, RSSHub) : gratuit, mais
   [interdit par X](https://docs.x.com/developer-guidelines), et des comptes ont été
   [suspendus en novembre 2026](https://github.com/vladkens/twscrape/issues/384). Écartée.
3. **Instances Nitter** : même interdiction ; 2 sur 17 répondaient à un programme lors d'un
   [test du 15 décembre 2026](https://ayewatch.ai/blog/other/nitter-instances-that-still-work). Écartée.
4. **Flux public d'un autre projet** : [follow-builders](https://github.com/zarazhangrui/follow-builders)
   déclare relever 26 comptes par l'API officielle et publie le résultat chaque jour en JSON.

## Décision

Option 4, avec une stratégie `x_feed` et une liste de comptes choisis.

- Les réponses et les posts sans thème reconnu sont écartés.
- Le texte sert à classer puis est jeté ; le site et la branche `data` n'ont que l'auteur, la
  date, les thèmes et le lien. Les [règles de X](https://docs.x.com/developer-terms/policy)
  limitent la redistribution des posts, et `data` est publique et garde son historique.
- Les liens sont reconstruits depuis la configuration, jamais repris du flux.

## Conséquences

- Aucun compte, clé ni dépense.
- Dépendance à un projet bénévole : il peut s'arrêter ou changer sans prévenir, et rien ne
  garantit que sa republication des posts respecte les règles de X.
- Comptes limités à sa liste, 3 posts par compte et par jour. Meta et Mistral n'y sont pas.
- Une journée de collecte manquée n'est pas rattrapée : le flux couvre 24 heures.
