# Thermite et la lecture JSON

## 16 décembre 2026

Mesures de bout en bout sur Apple M5, macOS 27.2 arm64, Rust 1.98.1 en mode release et Apple Clang 21. Base BloodC `ce4b0e4` avec les correctifs locaux de résolution des commandes et des options imbriquées. Thermite est fixé à `cdf23f6282a770307c2e441a2bddd00e19e9dbf6`. Les changements de lecture sont dans `rt/src/lib.rs`.

Chaque essai lance le binaire Blood avec `thermite lock` dans un projet vierge `examples/thermite-test`. Copier `plugins/cloudflare` sans les répertoires de tests dans une racine temporaire. Le seul fichier du projet est `thermite.js` contenant cette déclaration.

```js
const plugin = thermite.plugin("../../plugins/cloudflare", {})
```

Utiliser la racine temporaire comme HOME avec `PATH=/usr/bin:/bin` et `CI=1`. Chronométrer le processus entier avec une horloge monotone, hors copie et compilation. Les deux premiers essais de chaque version utilisent des racines distinctes. La dernière colonne réutilise la même racine pour toutes les versions en recréant le projet à chaque fois.

| Version cumulative | Essai 1 | Essai 2 | Vérification à chemin fixe |
|---|---:|---:|---:|
| Base | 25,240 s | 26,890 s | 17,736 s |
| Recherche des caractères à échapper sans copie | 16,685 s | 15,803 s | 13,627 s |
| Copie limitée à la sous-chaîne demandée | 5,263 s | 4,983 s | 5,231 s |
| Même lecture avec les correctifs du partage entre tâches et de stdin | — | — | 4,950 s et 4,878 s |

1. Après des dépassements de 120 s pendant le scénario AWS, le profil de `thermite lock` montrait 699 échantillons sur 732 dans la copie mémoire sous `b_jv_string`. Hypothèse retenue après mesure, la recherche copiait le document à chaque appel. `std.json.find_escape` parcourt désormais le stockage emprunté des chaînes, octets et listes. Les tests couvrent les 256 octets et les décalages extrêmes. Kani vérifie le premier caractère spécial sur six octets arbitraires pour tout décalage u64.
2. Sur Cloudflare après ce changement, 351 échantillons sur 393 impliquaient encore le clonage par `text`. La découpe emprunte maintenant la chaîne et ne copie que la plage demandée, avec vérification des bornes UTF-8. Les temps plus courts et le contrôle de sortie justifient de conserver les deux changements. Un essai AWS isolé a pris 12,993 s après les deux changements. Les scénarios AWS et Cloudflare ne sont pas directement comparables.

Les quatre versions ont produit un `thermite.lock` valide de 367 octets. À chemin fixe, tous les champs JSON sont égaux, y compris les deux empreintes du plugin et du catalogue, après exclusion du seul identifiant aléatoire du projet dont le format a été vérifié. Les tests de fond et les variations de charge ont pu affecter les durées. Cet échantillon ne mesure ni le débit global du compilateur ni un gain garanti pour tous les plugins.
