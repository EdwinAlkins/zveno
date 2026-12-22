# Mettre à jour les éléments épinglés

Zveno fixe la version exacte de ce qu'il télécharge, par un SHA de commit ou une empreinte SHA-256. Une version ne change donc jamais toute seule. En contrepartie, il faut regarder de temps en temps s'il y a du nouveau, par exemple une fois par mois et avant chaque release.

```sh
python3 tools/mises_a_jour.py
```

L'outil ne modifie rien. Il affiche la nouvelle valeur à recopier.

| Résultat | Sens | Que faire |
|---|---|---|
| `à jour` | Dernière version publiée | Rien |
| `MISE À JOUR` | Une version plus récente existe | Lire ses notes de version, puis suivre le tableau ci-dessous |
| `ANOMALIE` | Le SHA ne correspond pas à la version annoncée, ou un site n'a pas répondu | Relancer. Si l'écart reste, **ne rien publier** avant d'avoir compris pourquoi |

## Où changer quoi

| Élément | Fichier | À changer | À vérifier ensuite |
|---|---|---|---|
| Actions GitHub | `.github/workflows/*.yml` | SHA **et** version en commentaire. Dependabot propose ces changements chaque mois | Les contrôles de la pull request |
| Rust de la CI | `.github/workflows/*.yml` | `RUSTUP_TOOLCHAIN`, la même valeur dans les deux fichiers | `cargo clippy` et `cargo test` avec cette version |
| whisper.cpp | `tools/moteurs.sh` | `whisper_rev` et la version en commentaire | Voir « Moteurs » |
| llama.cpp | `tools/moteurs.sh` | `llama_rev` | Voir « Moteurs » |
| SDK Vulkan | `tools/moteurs.sh` | `sdk` et `sdk_sha256` | Voir « Moteurs » |
| Modèles d'IA | `apps/desktop/src/inference/model.rs` | Révision dans `url`, `sha256`, et la taille si elle change | Télécharger le modèle depuis les réglages, puis transcrire et résumer une réunion fictive |

Changer un seul élément à la fois : en cas de problème, on sait d'où il vient.

## Moteurs

Une nouvelle version peut modifier la vitesse ou la qualité, même si elle compile. Le script garde les sources déjà téléchargées, donc utiliser un cache neuf :

```sh
export MOTEURS_CACHE=$(mktemp -d)
sh tools/moteurs.sh sources vk && sh tools/moteurs.sh && sh tools/moteurs.sh vk
```

Relancer ensuite Zveno, puis transcrire et résumer une réunion fictive avant de valider.

### Versions essayées et écartées

**llama.cpp v1.2.0, le 22 décembre 2026.** L'outil continue donc de la proposer. Comparée à b12651 avec Qwen3.5-4B, sur des réunions fictives et un GPU Intel intégré (Arrow Lake) :

| | b12651 | v1.2.0 |
|---|---|---|
| Réponses, 4 cas sur processeur et 2 sur carte graphique | référence | identiques |
| Processeur, extraction de neuf phrases | 53,0 s | 46,0 s |
| Carte graphique, question courte, moteur déjà chaud | 6,5 à 6,9 s | 7,6 à 7,8 s |
| Carte graphique, première question | 7,8 à 7,9 s | 9,5 à 9,8 s |

Réessayer avec une version suivante. Il faudra alors lier `vk-shaderc/lib/Release/libshaderc_combined.a` au moteur graphique dans `moteurs.sh`, et joindre les licences de shaderc, glslang et SPIRV-Tools dans `licences.py`.

## Bibliothèques Rust

Elles sont figées dans `Cargo.lock`, empreintes comprises, et ne passent pas par cet outil.

```sh
cargo update --dry-run    # ce qui changerait
cargo update              # appliquer, puis relancer les tests
cargo audit               # failles connues (cargo install --locked cargo-audit)
```
