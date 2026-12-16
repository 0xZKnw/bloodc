# BloodC 0.4 en développement • Compilateur natif expérimental

Ce compilateur indépendant écrit en Rust produit de l’IR LLVM et un objet natif. Il lie les programmes à un runtime Rust. Python est utilisé pour les tests et le téléchargement des sources. Cette version prend en charge des parties de cinq dépôts publics d’Anomaly. Aucun des cinq produits complets n’a été validé.

## Essai

Rust stable avec Cargo, make et cc. Pour Linux x86-64 installer LLVM 19 partagé ou utiliser « make CARGO_FLAGS=--features=clang » avec Clang récent. Sur macOS Apple Silicon, installer les outils de développement Xcode. Le chemin Clang de macOS reste non testé. Le build Linux a été vérifié avec Rust 1.85.

    make
    ./target/release/bloodc tests/hello.blood
    ./target/program
    ./target/release/bloodc assembly
    ./target/bpack --help

Le binaire bpack compilé ici est limité au mode local. L’aide amont mentionne des fonctions indisponibles. Exemple de construction locale depuis un petit contexte de confiance

    mkdir -p demo
    printf 'FROM scratch\nCOPY hello /hello\n' >demo/Dockerfile
    echo 'Blood LLVM' >demo/hello
    ./target/bpack build --native -t demo:ci -o type=oci,dest=- demo >image.tar
    tar tf image.tar

## État de la branche de développement

Cette révision ajoute la vérification LLVM avec `--check`, le tri par clé, les échappements Unicode et la prise en charge partielle des services Unix de copie de fichiers. Le pont C génère une bibliothèque pour les 204 exports de Hex listés dans `tests/hex.exports`. Seule une partie de ces fonctions est testée à l’exécution. Plusieurs tests de Thermite hors de la sélection échouent encore, parfois avec un arrêt brutal du runtime.

Après `make corpus`, lancer `make extensions` sous Linux pour compiler les deux outils supplémentaires et tester le pont C. `thorn-versions` interroge un registre local. `casket-stage` matérialise les répertoires et fichiers d’une action sans lancer de commande. Utiliser des entrées de confiance et un chemin absolu neuf pour la destination. Un échec peut laisser une copie partielle.

    ./target/tools/thorn-versions /chemin/registre paquet latest
    ./target/tools/casket-stage examples/action.json "$PWD/target/stage-demo"
    ./target/release/bloodc assembly --test 'registry plan' --check

## Fonctionnalités de la version 0.3

Le compilateur sait sélectionner un fichier d’entrée au sein d’un dépôt, générer les fermetures de comparaison `|u64| -> Ordering` qui capturent des valeurs, comparer des vecteurs et compiler des blocs `test` avec leurs assertions. La prise en charge de JSON inclut les structures à schéma fini, les tableaux, les valeurs par défaut simples et une partie de `std.json.Value`. La syntaxe explicite `std.json.encode<T>` est une extension locale. Les types numériques, les motifs d’énumérations et le tri par comparateur restent partiels.

Après `make corpus`, ces commandes lancent des exécutables produits à partir des sources vérifiées.

    ./target/tools/thermite-main
    ./target/tools/thermite-args plan --stage dev --only x --json
    ./target/tools/casket-plan examples/action.json
    mkdir -p demo-registry/pkg
    echo '{"description":"test de recherche"}' >demo-registry/pkg/package.json
    touch demo-registry/pkg/build.js
    ./target/tools/thorn-search demo-registry recherche

Le premier programme est le benchmark original de Thermite. Les trois autres utilisent les points d’entrée Blood écrits dans `examples/` pour appeler les fonctions des dépôts. `thermite-args` affiche une sélection des arguments analysés. `casket-plan` écrit le plan en JSON sans exécuter l’action. `thorn-search` lit un registre local et affiche les résultats sans installer de paquet.

## Reproduire les tests

Sous Linux avec Python 3.10 ou plus récent et les attributs étendus disponibles

    make test
    make corpus
    ./target/release/bloodc target/corpus/thermite --entry blood/bench-producers/main.blood
    ./target/program
    ./target/release/bloodc assembly --test 'Dockerfile words'
    ./target/program
    ./target/release/bloodc target/corpus/hex --shared hex_spring_step,hex_sfx_render
    python3 tests/abi.py
    ./target/release/bloodc target/corpus/casket --driver tests/casket.blood
    ./target/program

La cible corpus télécharge les cinq archives à des révisions fixes et vérifie les SHA-256 des 357 fichiers .blood, manifestes compris. Elle écrit sous target/corpus. Pour réutiliser des sources locales de même contenu, lancer « make corpus CORPUS=/chemin/vers/les/cinq/depots ». Pour un build statique de bpack avec glibc statique, lancer « make test FLAGS=--static ». Les avertissements de glibc sur getaddrinfo et getpwuid_r concernent la bibliothèque standard Rust.

## Résultats sous Linux x86-64

Les tests du corpus sont ciblés. Le nombre de fichiers est un inventaire et ne mesure pas la compatibilité. Le compilateur indexe les déclarations puis ne génère que les symboles accessibles depuis les racines choisies. Les manifestes sont ignorés après inventaire.

| Projet | Fichiers | Vérifié | Limite constatée |
| --- | ---: | --- | --- |
| bpack | 23 | Point d’entrée original, suite assembly/verify.py inchangée, export OCI et Docker, liens et permissions | execute_plan renvoie une erreur, registres, RUN et multistage indisponibles |
| Casket | 13 | Décodage d’une action JSON, validation des racines, plan, arguments et répertoire | Le CLI bloque sur std.sys.SigSet, pas d’exécution isolée |
| Thorn | 35 | Recherche locale triée, noms, hash, chemins, versions et actions | Console.init non résolu, services et FFI manquants |
| Thermite | 199 | Deux benchmarks bench-producers, analyse des options, mode plan, SHA-256 | Le CLI complet bloque sur la méthode text, runtime JavaScript non validé |
| Hex | 87 | Deux exports C, 21 effets, ressorts, tempo, courbes et notes | Pas de build de l’application macOS ni du module WebAssembly |

Les deux programmes `blood/bench-producers/main.blood` et `mixed.blood` de Thermite sont compilés sans modifier leur source. Le premier vérifie 1 000, 3 000, 6 000 puis 12 000 références. Pour le second, `tests/integration.py` crée trois jeux TSV locaux, avec un résultat volontairement incorrect. Ces contrôles mesurent la justesse des résultats. Ils ne permettent aucune conclusion sur les performances comparées à la version officielle.

Le même script lance neuf tests Blood d’origine, trois de bpack et six de Thermite. Il recompile ensuite chaque test après inversion de sa première assertion dans une copie temporaire et exige un échec. Les pilotes de `tests/` couvrent d’autres fonctions individuellement. Les tests nécessitent les assertions Python activées.

Le test C de Hex compare 303 couples position-vitesse aux solutions analytiques de trois régimes d’amortissement avec une erreur absolue inférieure à 10⁻⁵. Pour chaque effet, il vérifie deux rendus identiques de 128 trames stéréo à 48 kHz, des échantillons finis et un pic non nul. La fidélité au rendu du compilateur officiel reste inconnue.

## Interface et limites

- `--entry` accepte un nom qualifié ou le chemin d’un fichier relatif au répertoire source. Le fichier doit déclarer un seul main. En cas de doublon dans le même espace de noms, la sélection par fichier donne priorité à une définition unique dans son dossier.
- `--test` exige un fragment de nom identifiant un seul bloc. `--driver` apporte un main externe.
- `--lib` accepte des noms séparés par des virgules et produit `target/program.o` avec l’ABI interne.
- `--shared` utilise les noms de `@export` et génère `target/exports.h` et `target/libblood.so` sous Linux. Le pont C accepte des tranches de 8 192 éléments au maximum (u8, u32, f32, f64), des arguments f32, f64 ou u32 et un retour void, u32, f32 ou f64. Chaque pointeur doit désigner une zone correctement alignée, lisible, initialisée et modifiable pour les tranches mutables. La longueur est exprimée en éléments. L’arène de l’appel est libérée au retour.

Le compilateur utilise le runtime construit dans le dossier du projet. Relancer `make` si le dossier est déplacé. Les sorties sous `target/` sont réutilisées. Vérifier le statut de compilation avant de lancer un binaire et éviter les compilations simultanées dans le même dossier.

Le résolveur récursif comprend une partie des espaces de noms, sans implémenter toutes les règles de visibilité et de paquets. Le contrôle des types, des effets et des emprunts reste incomplet. Les opérations peuvent échouer ou diverger silencieusement hors des cas testés. Les nombres et références partagent un mot de 64 bits, bit haut réservé. Certains calculs f32 utilisent f64. Dans les exécutables, les objets restent en mémoire jusqu’à la fin du processus. Limiter les tests à de petits exemples de confiance. Le runtime fournit les attributs Linux de bpack et refuse le moteur avancé. Les scripts verify_run et verify_images ne sont pas validés.

Les sources assembly et les tests amont inclus sont issus de https://github.com/anomalyco/bpack/tree/a4d2b79290c24c6a9cd91a9be79a07276f36d039/apps/assembly sous licence MIT (LICENSE-bpack). Les autres dépôts restent sur GitHub. Les versions et empreintes exactes se trouvent dans tests/corpus.json.
