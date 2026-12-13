"""Check relative links in tracked Markdown files: each must exist inside the repository."""
import argparse
import pathlib
import re
import subprocess
import sys
from urllib.parse import unquote

LINK = re.compile(r'\]\(([^)\s]+)(?:\s+"[^"]*")?\)')
BACKTICKS = re.compile(r"`+")
SCHEME = re.compile(r"^[a-z][a-z0-9+.-]*:")


def without_code_spans(line):
    """Drop inline code: a run of N backticks up to the next run of exactly N."""
    kept, position = [], 0
    while (opening := BACKTICKS.search(line, position)) is not None:
        kept.append(line[position : opening.start()])
        closing = next(
            (run for run in BACKTICKS.finditer(line, opening.end()) if len(run.group()) == len(opening.group())),
            None,
        )
        if closing is None:
            kept.append(opening.group())
            position = opening.end()
        else:
            position = closing.end()
    kept.append(line[position:])
    return "".join(kept)


def broken_links(root):
    files = subprocess.run(
        ["git", "-C", str(root), "ls-files", "-z", "*.md"], capture_output=True, text=True, check=True
    ).stdout.split("\0")[:-1]
    for name in files:
        path = root / name
        if not path.exists():
            continue
        fenced = False
        for number, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
            if line.lstrip().startswith("```"):
                fenced = not fenced
                continue
            if fenced:
                continue
            for target in LINK.findall(without_code_spans(line)):
                if target.startswith("#") or SCHEME.match(target):
                    continue
                relative = unquote(target.split("#", 1)[0])
                resolved = (path.parent / relative).resolve()
                if not resolved.is_relative_to(root):
                    yield name, number, target, "outside repo"
                elif not resolved.exists():
                    yield name, number, target, "missing"


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=pathlib.Path, default=pathlib.Path(__file__).resolve().parents[1])
    root = parser.parse_args().root.resolve()
    errors = list(broken_links(root))
    for name, number, target, reason in errors:
        print(f"{name}:{number}: {target} ({reason})")
    print(f"{len(errors)} broken link(s)", file=sys.stderr)
    sys.exit(1 if errors else 0)
