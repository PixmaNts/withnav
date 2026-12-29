#!/usr/bin/env python3
"""Check that the French and English Bosco guides have the same shape.

Same pages in the same summary order, same number of headings per level in each page, and the
same `sh` commands. Run:  python3 book-bosco/check-sync.py
"""
import re
import sys
from collections import Counter
from pathlib import Path

# The only words of an `sh` block that may differ between the two languages.
PLACEHOLDERS = {
    "vous@votre-serveur": "you@your-server",
    "/media/disque-externe/": "/media/external-disk/",
    "backups/NOM ": "backups/NAME ",
    "restore CHEMIN ": "restore BACKUP_PATH ",
    "CHEMIN_DE_LA_CLE": "KEY_PATH",
    "CHEMIN_DU_PROGRAMME": "PROGRAM_PATH",
    "ANCIENNE_VERSION": "OLD_VERSION",
    "NOUVELLE_VERSION": "NEW_VERSION",
}


def shape(text):
    headings, commands, fence = Counter(), [], None
    for line in text.splitlines():
        stripped = line.strip()
        if stripped.startswith("```"):
            fence = stripped[3:] if fence is None else None
            if fence == "sh":
                commands.append([])
        elif fence == "sh":
            code = re.sub(r"(^|\s)#.*", "", stripped)
            if code:
                commands[-1].append(code)
        elif fence is None and (match := re.match(r"(#+) ", line)):
            headings[len(match[1])] += 1
    return headings, ["\n".join(block) for block in commands]


def translate(command):
    for french, english in PLACEHOLDERS.items():
        command = command.replace(french, english)
    return command


root = Path(__file__).resolve().parent
fr, en = (
    {p.name: p.read_text(encoding="utf-8") for p in (root / lang / "src").glob("*.md")}
    for lang in ("fr", "en")
)
errors = [f"{name}: in one language only" for name in sorted(fr.keys() ^ en.keys())]
order = [re.findall(r"\]\((.+?)\)", book.get("SUMMARY.md", "")) for book in (fr, en)]
if order[0] != order[1]:
    errors.append("SUMMARY.md: the page order differs")
for name in sorted(fr.keys() & en.keys()):
    (fr_headings, fr_commands), (en_headings, en_commands) = shape(fr[name]), shape(en[name])
    if fr_headings != en_headings:
        errors.append(f"{name}: headings per level, fr {dict(fr_headings)}, en {dict(en_headings)}")
    if [translate(c) for c in fr_commands] != en_commands:
        errors.append(f"{name}: the sh code blocks differ")

if errors:
    print("\n".join(errors))
    sys.exit(1)
print(f"ok: {len(fr)} pages in step")
