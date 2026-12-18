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

## 16 décembre 2026, accès aux champs et opérations courantes

Base `c2567fd`, même machine, mêmes outils et même projet Cloudflare que ci-dessus. Deux cas du comparateur amont, `plugintest/life aws --only iam.Policy` et `plugintest/life aws --only cloudwatch.LogGroup`, dépassaient son délai de 300 s par commande. Les tests emploient les services simulés de Thermite. Sur la commande CloudWatch, un échantillonnage de la pile du processus actif a relevé 650 passages dans la sélection des opérations du runtime et 638 dans le ramasse-miettes sur 3 564 échantillons. Le code LLVM construisait une chaîne temporaire pour chaque lecture et écriture de champ.

Chaque ligne rapporte quatre lancements de `thermite lock` dans l’ordre A, B, B, A avec un projet recréé au même chemin. Les valeurs sont en secondes. Les contrôles comparent le JSON hors identifiant de projet, empreintes comprises.

| Essai | A avant | B après | B après | A avant | Décision |
|---|---:|---:|---:|---:|---|
| Champs statiques au lieu de clés temporaires | 4,705 | 3,924 | 3,640 | 4,691 | Retenu |
| Séparation des opérations courantes du reste de la bibliothèque | 3,651 | 3,146 | 2,839 | 3,998 | Retenu |
| Compilation de ce même IR avec Clang -O2 | 3,761 | 3,795 | 3,457 | 3,302 | Écart non concluant, option écartée |
| Enregistrement des références et lecture des codes d’opération | 3,248 | 3,206 | 2,876 | 3,464 | Retenu |

Le dernier essai est parti d’un second profil de CloudWatch. Sur 2 026 échantillons, 212 concernaient la validation UTF-8 et 163 l’enregistrement des racines du ramasse-miettes. Le compilateur produit lui-même les codes d’opération à partir de chaînes Rust et les encode octet par octet comme constantes LLVM. Le runtime vérifie cet invariant en mode debug. Le compilateur omet les racines des résultats garantis scalaires. La lecture des données et des clés dynamiques reste distincte. Un test Rust compare les accès statiques et dynamiques et contrôle que la taille occupée dans l’arène reste inchangée. Les tests Blood vérifient également la mutation d’un champ dans une collection.

Les sorties comparées sont égales après normalisation dans les quatre essais. Les deux variantes intermédiaires ne suffisent pas à établir le respect du délai AWS. Les variations de charge pendant les tests de fond rendent les chiffres de lignes différentes peu comparables. Les deux modifications du dernier essai ont été évaluées ensemble.

## 17 décembre 2026, recherche de variables dans PsychoScript

Base `e6ae4c0` avec les changements locaux de compatibilité, PsychoScript `89242281e2f44a5433cd0e3a83c8bb760ddfa105` et regex de Thermite `ebdfb7b`. Apple M5, macOS 27.2 arm64, Rust 1.98.1 en mode release et Apple Clang 21. Les durées concernent l’exécution des programmes déjà compilés.

- Le test amont 406 a dépassé le délai exploratoire de 100 s. Dans le profil du processus, 98 échantillons sur 167 se trouvent dans `comp_declare_pat`. À chaque déclaration, une boucle cherche un doublon en relisant les noms précédents. Pour 65 535 noms distincts, le coût de cette recherche croît comme le carré du nombre de noms.
- Hypothèse testée et retenue. Un index des valeurs scalaires du champ permet de sauter la boucle quand la clé manque. Le compilateur exige un compteur local `u32`, une seule condition d’égalité sur un champ, des accès indépendants du compteur en dehors de la ligne examinée et un incrément unitaire. Le runtime conserve le préfixe lors d’un ajout et l’abandonne en cas de mutation des lignes, de remplacement ou de collecte. En cas de correspondance possible ou de représentation non prise en charge, le programme exécute la boucle. Les tests Blood et Rust contrôlent les bornes, les alias, les remplacements et les ajouts. Kani vérifie la détection des écritures sur une liste et une ligne, avec deux indices inférieurs à quatre, une écriture arbitraire et un déroulage de neuf.
- Le premier essai du test 406 passe en 11,76 s (953 270 272 octets de mémoire résidente au pic). La référence est censurée à 100 s et les autres tests ont pu modifier la charge. On ne peut pas en déduire un facteur d’accélération précis. Les assertions d’origine acceptent 65 535 variables locales et refusent la suivante. Les paramètres et la taille maximale des objets sont aussi vérifiés.
- Le test 404 a également dépassé 100 s. Le profil montre notamment 207 échantillons sur 802 à une adresse de `bi_web_utf8_width`. L’exécutable initial passe en 232,11 s. Aucun changement de conversion de texte n’a été évalué. Le délai de ce seul test passe de 180 à 900 s pour conserver les 20 000 itérations et les limites mémoire du test amont. Cette modification ne mesure aucun gain de vitesse.

Après les autres compilations, le test 406 recompilé avec la garde finale sur le compteur local passe en **8,79 s** (952 975 360 octets au pic). La commande de compilation utilise `--test 'sync_dev #406' --native` avec le pont C autonome du corpus. La suite de 214 tests inclut aussi le test 404 avec son entrée complète.

Pour isoler la boucle, un programme réduit appelle une fonction qui cherche `s.frames[f].rows[i].name == value` avec `f = 0`, un compteur et des noms `u32`. Elle renvoie vrai si la clé est présente avec `kind == 1`, sinon elle ajoute la ligne avec ce genre et renvoie faux. Le programme vérifie 8 192 absences successives pour les noms de 0 à 8 191, puis la présence de 8 191 et une taille finale de 8 192. A désigne le binaire avant indexation et B le binaire indexé.

| Mesure en secondes, lancement inclus | A | B | B | A |
|---|---:|---:|---:|---:|
| Premier essai exploratoire sous charge | 7,88 | 0,21 | | |
| Binaire final, temps mural avec `time -p` | 2,08 | 0,21 | < 0,01 | 2,10 |
| Binaires déjà lancés, `perf_counter_ns` | 1,9641 | 0,0078 | 0,0076 | 1,9609 |

La résolution de `time -p` et le premier démarrage de B motivent la dernière série. Les temps de cet exemple réduit ne prédisent pas le gain global de PsychoScript.
