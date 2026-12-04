# ADR-0004 — Hébergement et budget de déploiement

- Statut : **accepté** (2026-12-04, révisé le même jour) — Netlify plafonné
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

Première décision : GitHub Pages avec un dépôt public. **Impossible** avec le compte
GitHub actuel : c'est un Enterprise Managed User, qui ne peut créer ni dépôt public
(« Public repositories are not permitted for Enterprise Managed Users ») ni, dans cette
entreprise, de dépôt privé dans son espace personnel.

Décision retenue : **Netlify plafonné** (option 1). Elle fonctionne quel que soit
l'hébergement du dépôt. Si un compte GitHub personnel est utilisé plus tard, GitHub
Pages redevient possible et cette ADR pourra être remplacée.

- Déploiement depuis GitHub Actions par la CLI Netlify ; build Git automatique de Netlify désactivé.
- Collecte quotidienne ; publication **au plus 3 fois par semaine**, et seulement si
  `public/` a changé (hash comparé au dernier déploiement).
- Garde dans le workflow : compter les déploiements de production du mois via l'API
  Netlify, et refuser au-delà de 15 (225 crédits sur 300, le reste pour la bande passante).
- Headers de sécurité via `netlify.toml`.

## Conséquences

- Le site est en retard de 2 à 3 jours au plus sur la collecte.
- Un secret `NETLIFY_AUTH_TOKEN` et un `NETLIFY_SITE_ID` sont nécessaires dans le dépôt.
- Minutes GitHub Actions : dépendent du compte qui hébergera le dépôt (≈ 150 min/mois
  estimées, à vérifier en M4).
- Le user-agent de collecte doit pointer vers une URL publique : celle du site Netlify
  (page « À propos ») ou celle du dépôt s'il est public.

- Le workflow sépare clairement « collecter / persister » et « publier » ;
  changer d'hébergeur ne touche qu'une étape.
- Les quotas doivent être revérifiés à chaque changement d'offre ; ils sont
  documentés dans `docs/operations.md` (M4).
