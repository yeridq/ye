import argparse
import json
from functools import cache
from pathlib import Path
from subprocess import check_output
from urllib.request import urlopen

ROOT = Path(__file__).resolve().parents[1]
OUTPUT = ROOT / "docs" / "THIRD_PARTY_NOTICES.md"
TARGET = "x86_64-pc-windows-msvc"


def packages():
    metadata = check_output(
        ["cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", TARGET],
        cwd=ROOT,
    )
    return sorted(
        (p for p in json.loads(metadata)["packages"] if p["source"]),
        key=lambda p: (p["name"], p["version"]),
    )


@cache
def upstream(url):
    with urlopen(url, timeout=30) as response:
        return response.read().decode("utf-8-sig")


def licenses(package):
    folder = Path(package["manifest_path"]).parent
    found = sorted(
        p for p in folder.iterdir()
        if p.is_file() and p.name.lower().startswith(("license", "licence", "copying", "unlicense", "notice"))
    )
    if found:
        return [p.read_text(encoding="utf-8-sig") for p in found]
    if package["name"] == "hex-slice" and package["version"] == "0.1.4":
        terms = (ROOT / "LICENSE").read_text(encoding="utf-8").split("\n\n", 2)[2]
        return ["hex-slice 0.1.4 declares MIT and lists Ceri Storey as author.\n\n" + terms]
    repository = package["repository"].rstrip("/")
    if not repository.startswith("https://github.com/"):
        raise ValueError(f"Review missing notices for {package['name']}")
    revision = json.loads((folder / ".cargo_vcs_info.json").read_bytes())["git"]["sha1"]
    name = "LICENSE-MIT" if repository.split("/")[-1] in {"jaq", "typos", "ristretto", "mp4ra-rust"} else "LICENSE"
    project = repository.removeprefix("https://github.com/")
    return [upstream(f"https://raw.githubusercontent.com/{project}/{revision}/{name}")]


def inventory(package):
    name, version = package["name"], package["version"]
    return f"| [{name} {version}](https://crates.io/crates/{name}/{version}/download) | {package['license']} |"


def generate(dependencies):
    rows = [
        "# Third-party notices",
        "",
        "This inventory covers the locked Windows x64 dependency graph, including build and test tools. "
        "Some packages are used only during development. Ye's own terms are in [LICENSE](../LICENSE).",
        "",
        "Each package links to its source archive, including the unmodified MPL-2.0 source for mp4parse. "
        "The license column follows package metadata. Where alternatives are offered, a package may ship "
        "several texts. Identical notices appear once.",
        "",
        "| Package and source | Declared license | Notices |",
        "| --- | --- | --- |",
    ]
    texts = {}
    for package in dependencies:
        links = []
        for text in licenses(package):
            text = "\n".join(line.rstrip() for line in text.strip().splitlines())
            if not text or "````" in text:
                raise ValueError(package["name"])
            number = texts.setdefault(text, len(texts) + 1)
            links.append(f"[{number}](#notice-{number})")
        rows.append(f"{inventory(package)} {', '.join(links)} |")
    for text, number in texts.items():
        rows.extend(["", f"## Notice {number}", "", "````text", text, "````"])
    OUTPUT.write_text("\n".join(rows) + "\n", encoding="utf-8", newline="\n")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--check", action="store_true", help="Check the package list offline after cargo fetch")
    args = parser.parse_args()
    dependencies = packages()
    if args.check:
        rows = [line.rsplit(" | ", 1)[0] + " |" for line in OUTPUT.read_text(encoding="utf-8").splitlines() if line.startswith("| [")]
        if rows != [inventory(p) for p in dependencies]:
            raise SystemExit("Refresh third-party notices with python scripts/notices.py")
    else:
        generate(dependencies)
