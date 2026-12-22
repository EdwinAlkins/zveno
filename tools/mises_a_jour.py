"""Compare les versions et SHA épinglés dans le projet aux dernières versions publiées.

Usage : python3 tools/mises_a_jour.py. Ne modifie rien. Guide : docs/mises-a-jour.md.
Réseau : github.com, lunarg.com, rust-lang.org et huggingface.co, sans compte ni clé.
Code de sortie : 0 tout est à jour, 1 mise à jour disponible, 2 anomalie ou vérification impossible.
"""

from concurrent.futures import ThreadPoolExecutor
import json
from pathlib import Path
import re
import subprocess
import sys
from urllib.request import Request, urlopen

ROOT = Path(__file__).resolve().parents[1]
WORKFLOWS = ROOT / ".github/workflows"
MOTEURS = ROOT / "tools/moteurs.sh"
MODELES = ROOT / "apps/desktop/src/inference/model.rs"
OK, NOUVEAU, ANOMALIE = "à jour", "MISE À JOUR", "ANOMALIE"


def get(url):
    with urlopen(Request(url, headers={"User-Agent": "mises-a-jour"}), timeout=20) as reply:
        return reply.read().decode()


def tags(repo):
    """Étiquettes d'un dépôt GitHub et commit de chacune."""
    out = subprocess.run(["git", "ls-remote", "--tags", f"https://github.com/{repo}"],
                         check=True, capture_output=True, text=True, timeout=60).stdout
    found = {}
    for line in out.splitlines():
        sha, ref = line.split("\t")
        name = ref.removeprefix("refs/tags/")
        # « ^{} » désigne le commit d'une étiquette annotée : il l'emporte.
        if name.endswith("^{}") or name not in found:
            found[name.removesuffix("^{}")] = sha
    return found


def number(tag):
    match = re.fullmatch(r"v?(\d+)\.(\d+)\.(\d+)", tag)
    return tuple(map(int, match.groups())) if match else None


def tagged(repo, sha, version):
    """Élément épinglé par SHA, avec sa version en commentaire."""
    known = tags(repo)
    if known.get(version) != sha:
        return ANOMALIE, f"{version} désigne {known.get(version, 'aucun commit')}, pas {sha}"
    last = max((t for t in known if number(t)), key=number)
    if number(last) <= number(version):
        return OK, version
    return NOUVEAU, f"{version} → {last}\n{known[last]}"


def llama(sha):
    # Le projet publie plusieurs séries d'étiquettes : suivre sa dernière release officielle.
    last = json.loads(get("https://api.github.com/repos/ggml-org/llama.cpp/releases/latest"))["tag_name"]
    known = tags("ggml-org/llama.cpp")
    names = [t for t, s in known.items() if s == sha]
    if not names:
        return ANOMALIE, f"{sha} ne correspond à aucune étiquette"
    if known[last] == sha:
        return OK, last
    return NOUVEAU, f"{names[0]} → {last}\n{known[last]}"


def sdk(version, sha):
    def official(v):
        return get(f"https://sdk.lunarg.com/sdk/sha/{v}/linux/vulkansdk-linux-x86_64-{v}.tar.xz.txt").split()[0]
    if official(version) != sha:
        return ANOMALIE, f"{version} : empreinte différente de celle de LunarG"
    last = get("https://vulkan.lunarg.com/sdk/latest/linux.txt").strip()
    if last == version:
        return OK, version
    return NOUVEAU, f"{version} → {last}\n{official(last)}"


def rust(versions):
    if len(versions) != 1:
        return ANOMALIE, f"versions différentes selon les workflows : {', '.join(sorted(versions))}"
    version = versions.pop()
    channel = get("https://static.rust-lang.org/dist/channel-rust-stable.toml")
    last = re.search(r'\[pkg\.rust\]\nversion = "(\S+)', channel).group(1)
    return (OK, version) if last == version else (NOUVEAU, f"{version} → {last}")


def model(repo, revision, name, sha):
    def digest(rev):
        files = json.loads(get(f"https://huggingface.co/api/models/{repo}/tree/{rev}"))
        return next((f["lfs"]["oid"] for f in files if f["path"] == name), None)
    if digest(revision) != sha:
        return ANOMALIE, "empreinte différente de celle du fichier épinglé"
    last = digest("main")
    if last == sha:
        return OK, "fichier inchangé"
    if last is None:
        return NOUVEAU, "fichier retiré de la dernière révision, celle épinglée reste disponible"
    head = json.loads(get(f"https://huggingface.co/api/models/{repo}"))["sha"]
    return NOUVEAU, f"fichier republié\nrévision {head}\nsha256   {last}"


def pinned():
    """Tout ce qui est épinglé : (nom, vérification)."""
    checks, versions, actions = [], set(), {}
    for path in sorted(WORKFLOWS.glob("*.yml")):
        text = path.read_text()
        versions |= set(re.findall(r"RUSTUP_TOOLCHAIN: (\S+)", text))
        for use in re.findall(r"uses: (.+)", text):
            if use.startswith("./"):
                continue
            match = re.fullmatch(r"([\w.-]+/[\w.-]+)\S*@([0-9a-f]{40}) # (v\S+)", use)
            if match:
                actions[match.groups()] = lambda m=match: tagged(*m.groups())
            else:
                actions[(use, "", "")] = lambda: (ANOMALIE, "à épingler : SHA complet et version en commentaire")
    checks += [(f"Action {key[0]}", check) for key, check in sorted(actions.items())]
    checks.append(("Rust (CI)", lambda: rust(versions)))

    text = MOTEURS.read_text()
    whisper = re.search(r"^whisper_rev=(\w{40}) # (v\S+)", text, re.M).groups()
    llama_rev = re.search(r"^llama_rev=(\w{40})", text, re.M).group(1)
    kit = re.search(r"^sdk=(\S+)\nsdk_sha256=(\w{64})", text, re.M).groups()
    checks += [("whisper.cpp", lambda: tagged("ggml-org/whisper.cpp", *whisper)),
               ("llama.cpp", lambda: llama(llama_rev)),
               ("SDK Vulkan", lambda: sdk(*kit))]

    found = re.findall(r'url: "https://huggingface\.co/([^/]+/[^/]+)/resolve/(\w{40})/([^"]+)",\s*'
                       r'sha256: "(\w{64})"', MODELES.read_text())
    if len(found) != 2:
        raise SystemExit(f"{len(found)} modèle(s) reconnu(s) au lieu de 2 : adapter tools/mises_a_jour.py")
    checks += [(f"Modèle {m[2]}", lambda m=m: model(*m)) for m in found]
    return checks


def attempt(check):
    try:
        return check()
    except Exception as error:  # Un site en panne ne doit pas cacher les autres résultats.
        return ANOMALIE, f"non vérifié ({type(error).__name__} : {error})"


def main():
    checks = pinned()
    with ThreadPoolExecutor(8) as pool:
        results = list(pool.map(lambda c: attempt(c[1]), checks))
    width = max(len(name) for name, _ in checks)
    for (name, _), (state, detail) in zip(checks, results):
        first, *rest = detail.split("\n")
        print(f"{name:<{width}}  {state:<11}  {first}")
        for line in rest:
            print(f"{'':<{width}}  {'':<11}  {line}")
    states = [state for state, _ in results]
    sys.exit(2 if ANOMALIE in states else 1 if NOUVEAU in states else 0)


if __name__ == "__main__":
    main()
