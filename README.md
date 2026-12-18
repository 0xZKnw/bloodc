# BloodC 0.4 en développement • Compilateur expérimental natif et WebAssembly

Ce compilateur indépendant écrit en Rust produit de l’IR LLVM pour la cible native ou wasm32. Il lie les programmes à un runtime Rust. Python est utilisé pour les tests et le téléchargement des sources. Cette version prend en charge des parties de six dépôts publics d’Anomaly. Sur macOS arm64, les dix points d’entrée de ces projets compilent, ainsi que les bibliothèques de PsychoScript et Hex et les deux modules WebAssembly de Hex.

## Essai

Rust stable avec Cargo, make et cc. Pour Linux x86-64 installer LLVM 19 partagé ou utiliser « make CARGO_FLAGS=--features=clang » avec Clang récent. Sur macOS Apple Silicon, installer les outils de développement Xcode. Les essais locaux utilisent Rust 1.98.1 et Apple Clang 21.

    make
    ./target/release/bloodc tests/hello.blood
    ./target/program
    ./target/release/bloodc assembly
    ./target/bpack --help

Le binaire bpack utilise le moteur Blood pour les constructions en plusieurs étapes, les bases locales et les téléchargements HTTPS. L’option `--native` sélectionne le chemin restreint pour les constructions locales simples. Exemple avec un contexte de confiance

    mkdir -p demo
    printf 'FROM scratch\nCOPY hello /hello\n' >demo/Dockerfile
    echo 'Blood LLVM' >demo/hello
    ./target/bpack build --native -t demo:ci -o type=oci,dest=- demo >image.tar
    tar tf image.tar

Pour exercer le moteur avancé hors ligne

    printf 'ARG BASE=scratch\nFROM ${BASE} AS src\nCOPY hello /hello\nFROM scratch\nCOPY --from=src /hello /message\n' >demo/Dockerfile
    BPACK_STORE="$PWD/images" ./target/bpack build --build-arg BASE=scratch -o type=oci,dest=image.tar demo
    python3 tests/bpack.py target/bpack

Le stockage et les archives doivent rester hors du contexte. La copie locale de bpack utilise aussi le fichier de certificats de macOS et télécharge les couches en série sur cette plateforme. Les instructions `RUN` nécessitent Linux amd64 et des espaces de noms utilisateur et de montage autorisés. Le test hors ligne vérifie le cache et le statut de sortie de `RUN` sur les hôtes Linux compatibles. Pour le parcours complet avec une base Alpine épinglée et accès au registre, lancer `python3 assembly/verify_run.py target/bpack` sur un tel hôte. Utiliser uniquement des entrées de confiance.

## État de la branche de développement

Le compilateur vérifie les bornes des littéraux entiers, les types scalaires et les structures connues dans les arguments, les initialisations et les retours. Il contrôle aussi les opérateurs arithmétiques et logiques, les conditions, les éléments de vecteurs et les résultats de branches dont les types sont connus. Les bornes des littéraux restent vérifiées quand un entier est choisi par un `if`, un `match` ou un `try`.

Les appels directs sont vérifiés par rapport aux clauses `needs` et `fails`. Les couches de `provide` ont une portée locale. Le compilateur vérifie les erreurs déclarées propagées avec `?` et distingue les traitements locaux par `try` et `??`. Si un `catch` couvre seulement une partie des variantes d’une énumération utilisateur, les autres erreurs doivent être propagées ou traitées.

Les emprunts d’un même appel sont comparés par variable, champ et indice. Le suivi inclut les alias passés par des champs, des éléments de vecteur, des branches et des retours déclarés avec `from`. Deux indices dynamiques peuvent désigner le même élément. Une lecture après un `move` explicite d’une valeur non copiable est rejetée dans les chemins suivis. Le compilateur suit les déplacements à travers les sorties de boucle et contrôle les arguments de `recur`. Un retour direct `-> view T` doit préciser ses sources avec `from { ... }`.

Les fonctions et les structures génériques sont spécialisées pour les types utilisés. Le compilateur accepte des arguments explicites comme `identity<u8>(42)` et infère des types à partir des arguments connus. Les fermetures typées acceptent zéro, un ou plusieurs paramètres. Elles conservent leur propre environnement entre les appels. Le fichier [tests/advanced.blood](tests/advanced.blood) combine ces fonctionnalités.

Dans les boucles, `defer` et `errdefer` s’exécutent en ordre inverse à la sortie de l’itération, y compris lors de `break`, `continue`, `recur`, d’un retour ou de la propagation d’une erreur. Hors des boucles, les nettoyages restent attachés à la sortie de la fonction. Les services Unix nécessaires à Casket couvrent notamment les processus, signaux et opérations sur fichiers.

### Compiler un paquet local

    make corpus
    ./target/release/bloodc target/corpus/casket --package cli
    ./target/program --version
    ./target/release/bloodc target/corpus/thermite/blood --package tmcli --check
    ./target/release/bloodc target/corpus/psychoscript/blood --package psychoscript --check
    ./target/release/bloodc assembly/package.blood --check

Avec `--package` ou un fichier `package.blood`, le résolveur suit les membres locaux de `workspace.blood`, les motifs `répertoire/*`, les dépendances nommées ou relatives et les champs `src` et `entry`. Il vérifie les cycles, les noms ambigus et les appels directs privés entre paquets. En l’absence de paquet local, `http`, `tls` et `tar` utilisent les primitives du runtime. La compilation classique par répertoire reste disponible pour les corpus sans manifestes complets.

### Contraintes, vues et fermetures

Les exemples de [tests/contracts.blood](tests/contracts.blood) décrivent les extensions prises en charge par BloodC. Le compilateur vérifie les contraintes lors de la spécialisation des fonctions et des structures, que les types soient explicites ou inférés.

    fn count<T: Integer + Copy>(value: T) -> T where T: Unsigned { value }
    fn choose<T: Eq>(value: T) -> view T from { value } { value }

Les contraintes séparées par `+` doivent toutes être satisfaites. `Integer`, `Signed` et `Unsigned` portent sur les entiers de taille connue. `Float` désigne les flottants. `Numeric` et `Ord` couvrent les types numériques, `Eq` les scalaires reconnus, `Copy` les scalaires hors chaînes et les types marqués copiables, et `Callable` les signatures de fermeture. Les contraintes inconnues sont refusées.

Une vue conserve la provenance des arguments désignés par `from`. Un emprunt peut passer par un alias, une branche ou une fermeture. Tant que la vue locale reste active, une écriture, un déplacement ou un emprunt mutable incompatible est refusé. Le contrôle porte aussi sur les paramètres `view`, sur les retours `Option<view T>` et sur le stockage d'une vue locale dans une variable de portée plus longue.

    let n = 1u8
    let next = ref || -> u8 { n += 1; n }
    let read = ref || -> u8 { n }
    assert next() == 2 && read() == 2 && n == 2

Une fermeture ordinaire capture une valeur. Avec `ref`, les variables capturées utilisent des cellules partagées du runtime. Elles peuvent survivre à la fonction qui les a créées. Une capture ne prolonge pas la durée de vie autorisée d'une vue. Le partage concerne les appels dans la même tâche.

    struct Stop {}
    fn invoke(f: || -> u8 fails { Stop }) -> u8 fails { Stop } { f()? }
    let bad = || -> u8 fails { Stop } { fail Stop {} }
    let result = invoke(bad) ?? 42

Les clauses `needs` et `fails` font partie de la signature d'une fermeture. Les effets sont contrôlés lors de la définition et à l'appel, y compris si la fermeture est un paramètre. Le compilateur compare les signatures avec leurs ensembles d'effets. Lorsqu'une fonction renvoie une fermeture, les clauses qui suivent le type de la fermeture décrivent cette dernière.

### Dépendances Git

Git doit être installé. Dans le tableau `deps` de `package.blood`, une dépendance peut cibler un commit précis. Voici le paquet JSON de Thermite.

    Dep {
        name: "jv",
        git: "https://github.com/anomalyco/thermite.git",
        rev: "ebdfb7bec21680ffb237337c4534891080a8c555",
        subdir: "blood/pkg/jv"
    }

    ./target/release/bloodc demo/package.blood --fetch
    ./target/release/bloodc demo/package.blood --check

La première commande autorise la récupération des dépendances Git déclarées localement. La seconde fonctionne hors ligne avec le cache `target/blood-deps` du répertoire courant. La révision doit être un identifiant de commit hexadécimal complet de 40 caractères. `subdir` est relatif à la racine du dépôt. Les URL HTTPS publiques et les dépôts locaux `file:///` sont pris en charge.

Le résolveur extrait uniquement les fichiers Blood ordinaires. Il refuse les liens symboliques de sources et les chemins sortant du dépôt téléchargé. Les dépendances par nom utilisent le fichier `workspace.blood` du dépôt téléchargé, y compris les motifs de répertoires. Les chemins relatifs restent dans ce dépôt. Les références Git transitives d'un manifeste téléchargé doivent déjà être en cache, et ce manifeste ne peut pas ouvrir de dépôt local. Utiliser uniquement des sources de confiance. Voir [le test sans réseau](tests/remote.sh).

### Périmètre restant

La prise en charge de `cli.parse_as` couvre les champs `bool`, `Option<str>` et `Vec<str>` de Thermite. Le lecteur ZIP traite les archives classiques sur un volume, stockées ou compressées par DEFLATE. Le lecteur XML couvre les jetons utilisés par les réponses S3. Ces primitives ne couvrent pas toute la bibliothèque standard de Blood.

Il n'y a pas de système général de traits personnalisés, de sous-typage des effets ou de preuve globale des durées de vie. L'analyse lexicale et celle des boucles peuvent refuser des programmes sûrs. Les captures complexes par motif, les dépendances par version ou registre et le contrôle exhaustif des capacités et des autorisations FFI restent incomplets.

### Construire Hex et Casket

Après `make corpus`, utiliser les cibles suivantes dans l’ordre. La compilation Wasm utilise Clang avec une cible wasm32, le linker livré avec Rust et la bibliothèque standard de cette cible. Les tests JavaScript utilisent Bun. Si `clang --print-targets` ne mentionne pas wasm32 sur macOS, installer LLVM avec Homebrew et lancer `WASM_CC="$(brew --prefix llvm)/bin/clang" make wasm-test`. Ce réglage concerne uniquement la génération WebAssembly.

    rustup target add wasm32-unknown-unknown
    rustup component add llvm-tools-preview
    make extensions
    make wasm-test
    make casket

`make hex-wasm` produit `target/studio.wasm` (218 fonctions) et `target/annotate-sfx.wasm` (37 fonctions). `make wasm-test` les reconstruit et vérifie les noms, l’absence d’imports, les tampons, la sélection d’onglets, les gestes et un rendu audio. Les modules exposent aussi `memory`, `blood_alloc` et `blood_free`. Ils ne fournissent pas les deux symboles auxiliaires `__wasm_call_ctors` et `__blood_last_trap_ptr` des modules de référence. L’intégration dans l’application Hex reste à vérifier.

`make casket` compile le point d’entrée original dans `target/casket`. Pour exécuter les tests amont, récupérer la même révision que dans `tests/corpus.json`. Pour Casket, le corpus minimal contient uniquement les sources Blood.

    git clone https://github.com/anomalyco/casket.git target/upstream-casket
    git -C target/upstream-casket checkout --detach aac4200949496e3ae3112e4cdd27910e9018d848
    make casket-test

La cible lance `validation`, `integration`, `lifetime` et `race`. Le test facultatif `make casket-test CASKET_SUITES=toolchain` a réussi avec les outils de développement macOS et les journaux reliés à un tube. La compilation interne a échoué avec la sortie d’erreur redirigée vers un fichier ordinaire. Ces tests ne prouvent pas la sûreté de l’isolation.

### Construire Thermite, PsychoScript et Thorn

`make corpus` construit PsychoScript autonome (`659dc3e`) et vérifie ses 45 exports, dont la sauvegarde et la restauration de session. Le test de l’API C active puis désactive la prise en charge de TypeScript avec `ps_runtime_set_typescript`. PsychoScript efface les annotations prises en charge sans vérifier les types. Les fichiers produits sur macOS sont `target/psychoscript-standalone`, `target/libpsychoscript-standalone.dylib` et `target/psychoscript-standalone.h`. Le dépôt public de Thermite fournit le paquet regex dont dépend PsychoScript.

    ./target/psychoscript-standalone --eval 'return 6*7'
    python3 tests/upstream.py psychoscript --filter '^"'

Thermite embarque une autre révision de PsychoScript. Récupérer ses données de test et son pont C à la révision du corpus.

    git clone https://github.com/anomalyco/thermite.git target/upstream-thermite
    git -C target/upstream-thermite checkout --detach ebdfb7bec21680ffb237337c4534891080a8c555
    make thermite-test

La cible construit les quatre exécutables et les 41 exports PsychoScript. Elle vérifie dans un dossier temporaire le cycle local `init`, `plan`, `apply`, `status`, `destroy` et appelle la bibliothèque depuis Python. Bun lance ensuite les 50 scénarios de `blood/semantics` avec le CLI compilé. L’exécutable et la bibliothèque sont copiés sous `target/`, dont `thermite`, `psychoscript` et `libpsychoscript.dylib` sur macOS. Relancer `make extensions` pour remettre les exports de Hex dans `libblood`.

Sur Mac Apple Silicon avec macOS 26 ou plus récent, CMake et Homebrew, préparer Thorn avec les bibliothèques natives.

    brew install openssl@3 xz zstd
    make thorn-test

La cible construit Thorn 0.3.8 (`916dd0c`) avec son registre officiel (`f9f95bb`) et produit `target/thorn`, `target/consumer` et `target/demo` directement à partir des sources Blood d’origine. Les tests couvrent le CLI hors ligne, les sorties du terminal, le catalogue, la restauration du cache, les profils, les journaux et les deux hôtes embarqués. La démonstration utilise le registre local de test de Thorn.

Le script utilise le paquet regex public de Thermite et une copie de `native.lock` adaptée aux versions Homebrew installées d’OpenSSL, xz et zstd. Il conserve les sommes de contrôle des archives. BloodC compile les hôtes directement, sans le SDK officiel. Le relais `tests/thorn_capture.c` présente deux tubes aux outils isolés et conserve le journal hors de leur espace de travail.

Deux tests supplémentaires téléchargent les outils après `make thorn-test`. Le premier utilise le registre embarqué pour construire Go 1.27.5 et recompiler un module hors ligne. Le second suit `MACOS.md` et sélectionne un ancien registre officiel (`f8fc0ad`) avec Go et Node 22 précompilés, uniquement pour ce test.

    bash target/thorn-build-916dd0c/thorn/tests/go.sh
    bash tests/thorn.sh --tools

Pour vérifier chaque point d’entrée et export séparément puis exécuter les tests Blood, lancer la commande suivante. Les tests de Thermite nécessitent un environnement temporaire libre et utilisent aussi des chemins fixes sous `/tmp`. Ne pas exécuter deux suites simultanément.

    make upstream-test UPSTREAM_FLAGS=--allow-missing-rust

Le détail est écrit dans `target/upstream.jsonl`. Les sélecteurs de Thorn viennent du corpus et sont compilés dans l’environnement natif décrit ci-dessus. Chaque export est vérifié avec `--check`. Les cibles `corpus`, `extensions` et `thermite-test` assurent l’édition de liens et les tests des bibliothèques. Par défaut, `make upstream-test` échoue si le test d’interopérabilité ne peut pas s’exécuter. L’option ci-dessus permet uniquement de signaler ce cas comme ignoré. Pour le rejouer avec l’ancien exécutable Rust de Thermite, utiliser

    python3 tests/upstream.py --rust-thermite /chemin/vers/thermite-rust --filter 'store round trips' --output target/interop.jsonl thermite

### Outils d’exemple

Après `make corpus`, lancer `make extensions` pour compiler les deux outils supplémentaires et tester le pont C. `thorn-versions` interroge un registre local. `casket-stage` matérialise les répertoires et fichiers d’une action sans lancer de commande. Utiliser des entrées de confiance et un chemin absolu neuf pour la destination. Un échec peut laisser une copie partielle.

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

Sous Linux ou macOS avec Python 3.10 ou plus récent et les attributs étendus disponibles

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

La cible `corpus` télécharge six archives à des révisions fixes et vérifie les SHA-256 des 422 fichiers `.blood`, manifestes compris, et du pont C de PsychoScript. Elle écrit sous `target/corpus`. Si un corpus antérieur est présent, utiliser un répertoire neuf avec `make corpus CORPUS=target/corpus-422` et garder le même réglage pour les autres cibles. Pour réutiliser des sources locales de même contenu, lancer `make corpus CORPUS=/chemin/vers/les/six/depots`. Pour un build statique de bpack avec glibc statique, lancer « make test FLAGS=--static ». Les avertissements de glibc sur getaddrinfo et getpwuid_r concernent la bibliothèque standard Rust.

## Résultats locaux sous macOS arm64

Les tests du corpus sont ciblés. Le nombre de fichiers est un inventaire et ne mesure pas la compatibilité. Le compilateur indexe les déclarations puis ne génère que les symboles accessibles depuis les racines choisies. Les manifestes sont ignorés après inventaire.

| Projet | Fichiers | Vérifié | Limite constatée |
| --- | ---: | --- | --- |
| bpack | 23 | Moteur Blood, export OCI et Docker, attributs étendus, étapes multiples, bases locales, registre HTTPS | RUN limité à Linux amd64 avec espaces de noms, push vers un registre indisponible |
| Casket | 13 | CLI original, validation, isolation, annulation, nettoyage et concurrence | Exécution Linux à vérifier |
| Thorn | 36 | CLI, démonstration et consommateur embarqué, recherche, versions, hachage Go et actions | Intégration native vérifiée sur Apple Silicon avec regex public |
| PsychoScript | 49 | CLI, 45 exports et 214 tests Blood dont un test de fuzz avec huit graines | Paquet regex public de Thermite |
| Thermite | 210 | 218 tests Blood, 50 scénarios, cycle local, deux benchmarks et 41 exports de PsychoScript | Interopérabilité avec le CLI Rust historique à vérifier |
| Hex | 87 | 255 exports natifs et Wasm, 21 effets, ressorts, tempo, courbes et notes | Seule une partie des fonctions a été exécutée |

Les deux programmes `blood/bench-producers/main.blood` et `mixed.blood` de Thermite sont compilés sans modifier leur source. Le premier vérifie 1 000, 3 000, 6 000 puis 12 000 références. Pour le second, `tests/integration.py` crée trois jeux TSV locaux, avec un résultat volontairement incorrect. Ces contrôles mesurent la justesse des résultats. Ils ne permettent aucune conclusion sur les performances comparées à la version officielle.

Le même script lance trois tests Blood de bpack et vingt-quatre de Thermite. Pour neuf de ces tests, il inverse la première assertion dans une copie temporaire puis exige un échec après recompilation. Les pilotes de `tests/` couvrent d’autres fonctions individuellement. Les tests nécessitent les assertions Python activées.

Le test C de Hex compare 303 couples position-vitesse aux solutions analytiques de trois régimes d’amortissement avec une erreur absolue inférieure à 10⁻⁵. Pour chaque effet, il vérifie deux rendus identiques de 128 trames stéréo à 48 kHz, des échantillons finis et un pic non nul. Le test Wasm compare quatre échantillons avec le module amont à 10⁻⁷ près. Il existe de petits écarts et la parité de l’ensemble du rendu reste à vérifier.

## Interface et limites

- `--entry` accepte un nom qualifié ou le chemin d’un fichier relatif au répertoire source. Le fichier doit déclarer un seul main. En cas de doublon dans le même espace de noms, la sélection par fichier donne priorité à une définition unique dans son dossier.
- `--test` exige un fragment de nom identifiant un seul bloc. Pour un test paramétré `(seed: u64)`, le programme généré accepte une graine décimale en premier argument et utilise zéro par défaut. `--driver` apporte un main externe.
- `--object` s’arrête après la production de `target/program.o`. Pour lier un objet hôte de confiance, passer `--native host.o`. Les signatures natives prises en charge sont décrites dans `src/host.abi`. Les pointeurs et fonctions de rappel doivent rester valides pendant leur utilisation.
- `--lib` accepte des noms séparés par des virgules et produit `target/program.o` avec l’ABI interne.
- `--shared` utilise les noms de `@export` et génère `target/exports.h` et une bibliothèque `target/libblood.so` sous Linux ou `target/libblood.dylib` sous macOS. Le pont C accepte des tranches de 16 Mio au maximum pour u8 et de 8 192 éléments pour u16, i32, u32, f32 et f64, des arguments scalaires u16, i32, u32, i64, u64, f32 ou f64 et les mêmes types en retour sauf u16, plus void. Chaque pointeur doit désigner une zone correctement alignée, lisible, initialisée et modifiable pour les tranches mutables. La longueur est exprimée en éléments. Le runtime conserve les objets nécessaires aux identifiants encore actifs entre les appels.
- `--wasm --shared` écrit `target/libblood.wasm`. Les tranches utilisent un pointeur et un nombre d’éléments sur 32 bits. Allouer avec `blood_alloc(octets, alignement)` en choisissant un alignement de 1, 2, 4, 8 ou 16. Libérer avec `blood_free(pointeur, octets)`. Les accès sont limités à la taille du tampon alloué.

Le compilateur utilise le runtime construit dans le dossier du projet. Relancer `make` si le dossier est déplacé. Les sorties sous `target/` sont réutilisées. Vérifier le statut de compilation avant de lancer un binaire et éviter les compilations simultanées dans le même dossier.

Le résolveur récursif comprend une partie des espaces de noms, sans implémenter toutes les règles de visibilité et de paquets. Le contrôle des types, des effets et des emprunts reste incomplet. Les opérations peuvent échouer ou diverger silencieusement hors des cas testés. Les entiers négatifs et les u64 dont le bit haut vaut 1 sont stockés dans l’arène pour les distinguer des références et de `None`. Certains calculs f32 utilisent f64. Le runtime natif recycle les objets inaccessibles à l’entrée des fonctions Blood. Chaque tâche reçoit une copie de l’état initial. En mode natif, les tâches peuvent partager explicitement une valeur avec `Shared.new_mutex` et `Shared.with_mutex`. Le service HTTP ne suit pas les redirections. Limiter les tests à de petits exemples de confiance. Le runtime fournit les attributs Linux de bpack et refuse le moteur avancé. Les scripts verify_run et verify_images ne sont pas validés.

Les sources assembly et les tests amont inclus sont issus de https://github.com/anomalyco/bpack/tree/a4d2b79290c24c6a9cd91a9be79a07276f36d039/apps/assembly sous licence MIT (LICENSE-bpack). Les autres dépôts restent sur GitHub. Les versions et empreintes exactes se trouvent dans tests/corpus.json.
