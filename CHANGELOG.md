# Changelog

One section per version, newest first. The section is used as the text of the GitHub release.

## 0.1.4

### New

- **Install or update with one command.** The [website](https://edwinalkins.github.io/zveno/#install) now has a command to paste in a terminal. It always downloads the latest version, then installs it.

The app itself is the same as 0.1.3. If you already have that version, you do not need to update.

### Install

1. Download `zveno_0.1.4_amd64.deb` below.
2. In the download folder, run `sudo apt install ./zveno_0.1.4_amd64.deb`.

**You need** Ubuntu 24.04 or later, Linux Mint 22 or Debian 13, and an x86-64 processor with AVX2. This is an early alpha: please [report problems](https://github.com/EdwinAlkins/zveno/issues).

## 0.1.3

### Fixed

- **One bad point no longer spoils a whole part of the summary.** When the local model wrote a point Zveno could not accept, the whole part was thrown away and written again, which could take several more minutes. Now only that point is left out.
- The local model now cites at most eight passages for each point, which avoids one cause of these errors.
- The technical log no longer shows a false warning each time the summary engine starts, and it says more clearly why a point was left out.

A point that is left out is not shown in the summary. The full transcript is always there to check.

### Install

1. Download `zveno_0.1.3_amd64.deb` below.
2. In the download folder, run `sudo apt install ./zveno_0.1.3_amd64.deb`.

**You need** Ubuntu 24.04 or later, Linux Mint 22 or Debian 13, and an x86-64 processor with AVX2. This is an early alpha: please [report problems](https://github.com/EdwinAlkins/zveno/issues).

## 0.1.2

### Fixed

- **Summaries of busy meetings no longer fail** because one part of the transcript was too dense for the local model. Zveno now splits that part and tries again. This can take several more minutes.
- If a few passages still cannot be summarized, you get the rest of the summary, with the times of the passages to read in the transcript.
- The error message is clearer when no summary can be written.

If a summary failed before, open the meeting and choose **Write the summary** again. Your transcript is still there.

### Install

1. Download `zveno_0.1.2_amd64.deb` below.
2. In the download folder, run `sudo apt install ./zveno_0.1.2_amd64.deb`.

**You need** Ubuntu 24.04 or later, Linux Mint 22 or Debian 13, and an x86-64 processor with AVX2. This is an early alpha: please [report problems](https://github.com/EdwinAlkins/zveno/issues).

## 0.1.1

### New

- **Choose a light or dark theme** in Settings → General → Appearance.

### Fixed

- Zveno now follows your desktop's light or dark mode. It was always dark before.

### Install

1. Download `zveno_0.1.1_amd64.deb` below.
2. In the download folder, run `sudo apt install ./zveno_0.1.1_amd64.deb`.

**You need** Ubuntu 24.04 or later, Linux Mint 22 or Debian 13, and an x86-64 processor with AVX2. This is an early alpha: please [report problems](https://github.com/EdwinAlkins/zveno/issues).

## 0.1.0

**Zveno takes notes during your meetings, transcribes them and drafts the summary, all on your Linux computer.**

This is the first public version. It is an early alpha: expect rough edges, and please [report problems](https://github.com/EdwinAlkins/zveno/issues).

### What you can do

- **Take notes** in a simple editor that saves by itself, or dictate them.
- **Transcribe a meeting** from your microphone and the computer's sound, in English or French.
- **Get a draft summary** with decisions and actions. Zveno suggests who does what, and you confirm.
- **Find things again** by searching, or by asking a question about your meetings.
- **Connect** Google Calendar, or an AI agent such as Claude or Codex, if you want to.

### Install

1. Download `zveno_0.1.0_amd64.deb` below.
2. In the download folder, run `sudo apt install ./zveno_0.1.0_amd64.deb`.
3. Open Zveno and accept the model download, about 3.3 GB.

**You need** Ubuntu 24.04 or later, Linux Mint 22 or Debian 13, and an x86-64 processor with AVX2 (Intel since 2013, AMD since 2015).

### Good to know

- Audio is never written to disk. Nothing goes to an external AI unless you turn it on.
- Without a graphics card, the summary of a long meeting can take 10 to 20 minutes.
- Remote participants are not told apart in the transcript.
