# ADR-0004 — Hébergement et budget de déploiement

- Statut : **accepté** (2026-12-04, révisé le même jour) — GitHub Pages, dépôt public
- Date : 2026-12-04

## Problème

La spec prévoit une collecte quotidienne et une publication sur Netlify.
Conditions Netlify en vigueur (documentation officielle consultée le 2026-12-04) :

- Comptes créés depuis le 2025-09-04 : plans à crédits. Free = **300 crédits/mois**, limite dure.
- Déploiement de production = **15 crédits** (les minutes de build ne sont plus
  comptées) ; deploy previews / branch deploys = 0 crédit.
- Bande passante = 20 crédits/Go ; requêtes = 2 crédits / 10 000.
- Crédits épuisés → **tous les projets du compte sont mis en pause** (« Site not available »).

Un déploiement quotidien coûte 30 × 15 = 450 crédits par mois, au-delà du quota.
Même 20 déploiements (300 crédits) ne laissent rien pour le trafic.

## Options

1. **Netlify, déploiement plafonné** depuis GitHub Actions via CLI (auto-build
   Git désactivé), seulement si le site a changé, au plus 3 fois par semaine
   (≈ 13 × 15 = 195 crédits ; reste ≈ 5 Go de bande passante).
2. **GitHub Pages** (`actions/deploy-pages`) : gratuit pour un dépôt public,
   pas de facturation au déploiement, limites souples (1 Go de site, 100 Go/mois
   de bande passante, ~10 builds/heure). Aucun compte ni secret externe.
3. **Cloudflare Pages** : quotas gratuits généreux, mais un compte et un token de plus.
4. **Netlify avec un plan payant** : contraire à l'objectif de gratuité.

## Analyse

| | Netlify plafonné | GitHub Pages | Cloudflare Pages |
|-|------------------|--------------|------------------|
| Coût | 0 si discipline stricte | 0 | 0 |
| Fraîcheur | 2–3 jours | Quotidienne | Quotidienne |
| Risque de mise en pause | Oui (compte entier) | Non | Faible |
| Secrets | Token Netlify | Aucun | Token CF |
| Headers de sécurité personnalisés | Oui (`netlify.toml`) | **Non** (pas de headers HTTP personnalisés) | Oui (`_headers`) |
| Dépôt privé | OK | Nécessite un plan payant | OK |

La spec exige des headers de sécurité. GitHub Pages ne permet pas de définir de
headers HTTP (on peut seulement ajouter une CSP par `<meta>`, ce qui est partiel).
Pour un site statique sans formulaire, sans cookie et sans contenu utilisateur,
le risque est faible, mais c'est un écart avec la spec.

## Recommandation

- Si le dépôt est **public** et que l'écart sur les headers est accepté : **GitHub Pages**,
  avec publication quotidienne et zéro risque de quota.
- Sinon : **Netlify plafonné** (option 1), avec une garde dans le workflow
  qui compte les déploiements du mois (via l'API Netlify) et refuse d'en faire au-delà
  de 15.

Dans les deux cas : la collecte reste quotidienne, et la publication n'a lieu
que si `public/` a changé.

## Décision

**GitHub Pages**, dépôt public `cblgn/ai-watcher`, publication quotidienne seulement si
`public/` a changé (déploiement par `actions/deploy-pages`).

- L'écart sur les headers HTTP est accepté : CSP posée par `<meta http-equiv>`, site sans
  script tiers, sans cookie ni contenu utilisateur.
- Netlify plafonné reste l'option de repli ; l'étape de déploiement est isolée dans le workflow.

Historique : le compte GitHub d'entreprise utilisé en premier (Enterprise Managed User)
ne pouvait créer aucun dépôt, ni public ni privé, ce qui avait fait retenir Netlify
plafonné. Le dépôt a finalement été créé sur un compte personnel, et GitHub Pages
redevient possible.

## Conséquences

- Aucun secret ni compte externe pour publier ; permissions `pages: write` et
  `id-token: write` dans le workflow de publication.
- Dépôt public : minutes Actions illimitées, mais workflows planifiés désactivés après
  60 jours sans activité ; vérification de fraîcheur et procédure de réactivation en M4.
- Le user-agent de collecte pointe vers le dépôt public.
- Le workflow sépare clairement « collecter / persister » et « publier » ;
  changer d'hébergeur ne touche qu'une étape.
- Les quotas doivent être revérifiés à chaque changement d'offre ; ils sont
  documentés dans `docs/operations.md` (M4).
