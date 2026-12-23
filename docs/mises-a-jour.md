# Updating pinned items

Zveno pins the exact version of everything it downloads, with a commit SHA or a SHA-256 checksum, so a version never changes on its own. The trade-off is that someone has to check for new versions from time to time, for example once a month and before each release.

```sh
python3 tools/mises_a_jour.py
```

The tool changes nothing. It prints the new value to copy. Its output is in French.

| Result | Meaning | What to do |
|---|---|---|
| `à jour` (up to date) | Latest published version | Nothing |
| `MISE À JOUR` (update) | A newer version exists | Read its release notes, then follow the table below |
| `ANOMALIE` (anomaly) | The SHA does not match the stated version, or a site did not respond | Run it again. If the mismatch remains, **publish nothing** until you understand why |

## What to change, and where

| Item | File | What to change | What to check afterwards |
|---|---|---|---|
| GitHub Actions | `.github/workflows/*.yml` | SHA **and** the version in the comment. Dependabot suggests these changes every month | The pull request checks |
| Rust in CI | `.github/workflows/*.yml` | `RUSTUP_TOOLCHAIN`, with the same value in both files | `cargo clippy` and `cargo test` with that version |
| whisper.cpp | `tools/moteurs.sh` | `whisper_rev` and the version in the comment | See "Engines" |
| llama.cpp | `tools/moteurs.sh` | `llama_rev` | See "Engines" |
| Vulkan SDK | `tools/moteurs.sh` | `sdk` and `sdk_sha256` | See "Engines" |
| AI models | `apps/desktop/src/inference/model.rs` | Revision in `url`, `sha256`, and the size if it changes | Download the model from the settings, then transcribe and summarize a fictional meeting |

Change one item at a time: if something breaks, you know where it comes from.

## Engines

A new version can change speed or quality even if it compiles. The script keeps sources it has already downloaded, so use a fresh cache:

```sh
export MOTEURS_CACHE=$(mktemp -d)
sh tools/moteurs.sh sources vk && sh tools/moteurs.sh && sh tools/moteurs.sh vk
```

Then restart Zveno, and transcribe and summarize a fictional meeting before accepting the new version.

### Versions tried and rejected

**llama.cpp v1.2.0, on December 22, 2026.** The tool therefore keeps suggesting it. Compared with b12651 using Qwen3.5-4B, on fictional meetings and an integrated Intel GPU (Arrow Lake):

| | b12651 | v1.2.0 |
|---|---|---|
| Answers, 4 cases on the processor and 2 on the graphics card | reference | identical |
| Processor, extraction from nine sentences | 53.0 s | 46.0 s |
| Graphics card, short question, engine already warm | 6.5 to 6.9 s | 7.6 to 7.8 s |
| Graphics card, first question | 7.8 to 7.9 s | 9.5 to 9.8 s |

Try again with a later version. The graphics engine will then need to be linked with `vk-shaderc/lib/Release/libshaderc_combined.a` in `moteurs.sh`, and the shaderc, glslang and SPIRV-Tools licenses added in `licences.py`.

## Rust libraries

They are pinned in `Cargo.lock`, checksums included, and are not covered by this tool.

```sh
cargo update --dry-run    # what would change
cargo update              # apply, then run the tests again
cargo audit               # known vulnerabilities (cargo install --locked cargo-audit)
```
