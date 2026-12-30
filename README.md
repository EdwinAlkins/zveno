<p align="center">
  <a href="https://edwinalkins.github.io/zveno/"><img src="packaging/deb/zveno.svg" width="96" height="96" alt="Zveno logo"></a>
</p>

<h1 align="center">Zveno</h1>

<p align="center">
  <a href="https://edwinalkins.github.io/zveno/"><strong>Website</strong></a> ·
  <a href="https://github.com/EdwinAlkins/zveno/releases">Download</a> ·
  <a href="#install">Install</a>
</p>

A local-first AI meeting notebook for Linux, built with Rust and [egui](https://github.com/emilk/egui). Zveno takes your notes, transcribes the meeting and drafts a summary, all on your computer.

> **Early alpha.** Expect rough edges. Zveno is an independent project, not affiliated with Granola or any other product.

## Features

- **Notes first.** A plain Markdown editor that saves by itself and works without audio, AI or a network.
- **Local transcription** of your microphone and the computer's sound, with [Whisper](https://github.com/ggml-org/whisper.cpp), in English or French.
- **Draft summaries** after the meeting: key points, decisions, actions and open questions, each linked to its source passage.
- **Action items** stay suggestions (“Kevin?”) until you confirm the owner and due date. Unconfirmed ones are left out of the follow-up email.
- **Dictation** into a note with the microphone button or `Ctrl+D`, transcribed on your computer. Not available during a recording.
- **Questions** about one meeting or all of them, and a quick catch-up if you missed the last few minutes.
- **AI agents**, optional: let Claude, Codex, Hermes or another MCP client read your notes and transcripts.
- **Google Calendar**, read-only, through its secret iCal address or an export. Zveno reminds you before a meeting.
- **Search** across notes and transcripts, and Markdown export.
- **English and French**, for both the interface and the AI answers.

## Privacy

- Notes and transcripts are stored in `~/.local/share/zveno`, on your computer. They are not encrypted by Zveno.
- Audio stays in memory. It is never written to disk.
- Transcription and summaries run locally by default.
- An external AI provider (any OpenAI-compatible API) is optional. Nothing is sent until you set it up and tick the consent box. The key is kept in the system keyring.
- Access for AI agents (MCP) is off by default and read-only. When it is on, an agent can read all your notes and transcripts, and may send what it reads to its provider.
- Zveno connects to the internet to download models when you ask, to read your calendar if you add its address, and to reach the provider you choose.
- At startup and once a day, Zveno reads the list of versions on its website to tell you about updates. The request contains nothing about you, your computer or your notes, but GitHub, which hosts the site, sees your IP address. You can turn this off in Settings › General. Nothing is installed automatically.

Tell participants before you record. Zveno offers a ready-made message, and the law may require their consent.

## Install

You need **Ubuntu 24.04 or later**, Linux Mint 22 or Debian 13 ([tested distributions](#tested-distributions)), on an x86-64 computer with AVX2 (Intel since 2013, AMD since 2015). Download the `.deb` from this repository's Releases page, then:

```sh
sudo apt install ./zveno_*_amd64.deb
zveno
```

On first use, Zveno offers to download the models, which are not in the package:

| Model | Used for | Size | Where |
|---|---|---|---|
| Whisper large-v3-turbo | Transcription | 548 MiB | **Settings → Audio** |
| Qwen3.5 4B | Summaries and questions | 2.7 GB | **Settings → AI assistant** |

If no release is available yet, [build it from source](#build-from-source).

To uninstall, run `sudo apt remove zveno`. Your notes stay in the data folder.

### Tested distributions

Checked in Docker on 22 December 2026, with version 0.1.0:

| Distribution | Install | Window and sample notebook | Transcription and AI |
|---|---|---|---|
| Ubuntu 24.04 | ✅ `.deb` | ✅ | Not tested |
| Ubuntu 25.10 | ✅ `.deb` | ✅ | Not tested |
| Ubuntu 26.04 | ✅ `.deb` | ✅ | ✅ |
| Linux Mint 22 | ✅ `.deb` | ✅ | Not tested |
| Debian 13 | ✅ `.deb` | ✅ | ✅ |
| Fedora 43 | No package yet¹ | ✅ | ✅ |
| Arch Linux | No package yet¹ | ✅ | ✅ |
| openSUSE Tumbleweed | No package yet¹ | ✅ | ✅ |
| Ubuntu 22.04, Debian 12 | ❌ Too old (glibc 2.39 required) | – | – |

¹ Tested by copying the program files from the `.deb` and installing the libraries by hand.

These tests used a virtual X11 screen, with models running on the processor. They do not cover microphone and system sound, Wayland, notifications, the top bar icon, the keyring or graphics card acceleration.

## Connect an AI agent

1. Turn on **Settings → AI assistant → Enable MCP**.
2. Click **Set up in an agent…** and follow the steps for Claude Code, Claude Desktop, Codex or Hermes.

With the `.deb` package, the commands are:

```sh
claude mcp add --scope user zveno -- /usr/bin/zveno mcp        # Claude Code
codex mcp add zveno -- /usr/bin/zveno mcp                      # Codex
hermes mcp add zveno --command /usr/bin/zveno --args mcp       # Hermes Agent
```

Any MCP client that can start a local program works with `/usr/bin/zveno mcp`. Turning the setting off takes effect at once.

## Choose the language

**Settings → General → Application language** changes the interface and the AI answers at once. By default, Zveno follows your system.

The language spoken in the meeting is a separate choice, in **Settings → Audio** or before each recording. A meeting held in French can produce an English summary. Existing notes are never translated.

## Known limits

- Developed on Ubuntu with GNOME. See [tested distributions](#tested-distributions) for the others.
- Transcription handles one language per recording, English or French.
- Your microphone and the computer's sound are kept apart, but remote participants are not told apart from each other.
- Without a suitable graphics card, a summary can take 10 to 20 minutes for a long meeting. Vulkan acceleration can be turned on in the settings.
- Very long recordings have not been fully validated yet.
- AI makes mistakes. Check the source passages, and confirm owners and due dates.

## Build from source

You need stable Rust with Cargo, `g++`, CMake and Git:

```sh
sudo apt install build-essential cmake git pkg-config libdbus-1-dev pulseaudio-utils
```

Build the two local engines, then the application:

```sh
sh tools/moteurs.sh sources       # once: downloads whisper.cpp and llama.cpp at pinned versions
sh tools/moteurs.sh               # engines for the processor
cargo run --release --locked -p zveno
```

Without the engines, notes still work, but there is no local transcription or summary. For the optional graphics card engines, run `sh tools/moteurs.sh sources vk` (adds the 400 MB Vulkan SDK), then `sh tools/moteurs.sh vk`.

To build the `.deb`, also install `dpkg-dev` and `fakeroot`, build the graphics card engines, then:

```sh
cargo build --release --locked -p zveno
sh tools/paquet_deb.sh            # writes target/deb/zveno_<version>_amd64.deb
```

### Try it with fictional meetings

```sh
cargo run --release --locked -p zveno --example demo -- /tmp/zveno-demo
cargo run --release --locked -p zveno -- --dossier /tmp/zveno-demo
```

The first command creates a sample notebook in a new folder. Your own notes are not touched.

## Contributing

Issues and pull requests are welcome, in English or French. Code comments and the maintenance guides are in French.

Before opening a pull request:

```sh
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
```

Interface text lives in [Fluent](https://projectfluent.org) files, one per language: `apps/desktop/i18n/en/zveno.ftl` and `apps/desktop/i18n/fr/zveno.ftl`. Use it in the code with `tr!("settings")`; English is the reference and the tests check that no language is missing a text. Everything related to meeting content (AI instructions, summary templates, exported documents), the MCP tools and the command line messages keep both languages side by side in the code with `t!("Rechercher", "Search")`, or `tf!` when the text contains values. Please use fictional data only: never attach a real meeting to an issue.

## Publish a release

`python3 tools/mises_a_jour.py` compares the pinned versions with the latest ones ([guide](docs/mises-a-jour.md)). Then:

1. Add a `## <version>` section to [CHANGELOG.md](CHANGELOG.md): it becomes the text of the release.
2. Change `version` in `apps/desktop/Cargo.toml`, run `cargo check` to update `Cargo.lock`, and commit.
3. Create and push the matching tag, for example `git tag v0.1.0 && git push origin v0.1.0`.

GitHub runs the checks, builds the engines and the `.deb`, tests it in a clean Ubuntu, and attaches it to a **draft** release. Review the draft, then click "Publish". The website is then updated with the new version, and Zveno tells its users about it. To try without publishing, run "Release" by hand from the Actions tab.

Publish the `.deb` built by GitHub, not a local one: a local build contains folder paths from your computer. To test a local package in Docker, run `sh tools/essai_paquet.sh`.

## License

Copyright (C) 2026 William Nauroy. Free software under the [GNU Affero General Public License v3.0](LICENSE) (`AGPL-3.0-only`), with no warranty. If you distribute Zveno, modified or not, you must provide its source code under the same license. Third-party components keep their own licenses, included in the package. AI models are not included and have their own licenses.
