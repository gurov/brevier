#!/usr/bin/env python3
"""Манифест Scoop (`bucket/brevier.json`) на выпуск.

    packaging/scoop.py <версия> <SHA256SUMS>

Бакет — этот же репозиторий: `scoop bucket add brevier https://github.com/gurov/brevier`
(Scoop берёт манифесты из `bucket/`). Ставится zip выпуска — та же папка, что
у установщика, без регистрации в системе: ярлык в меню «Пуск» и `brevier`
в PATH. Сумму zip знает только собранный выпуск, поэтому манифест пишет задача
`scoop` в `release.yml` после релиза; `autoupdate` — для `checkver` самого Scoop.
"""

import json
import sys
from pathlib import Path

REPO = "https://github.com/gurov/brevier"
ZIP = "brevier-{version}-windows-x86_64.zip"
MANIFEST = Path(__file__).resolve().parent.parent / "bucket" / "brevier.json"


def manifest(version: str, digest: str) -> dict:
    return {
        "version": version,
        "description": "A browser for reading: web pages without JavaScript, "
        "in typography you choose",
        "homepage": "https://brevier.bizibah.com/",
        "license": "MIT|Apache-2.0",
        "notes": "Brevier from Scoop is not registered as a browser or for opening "
        "files; the installer from the release page does that.",
        "architecture": {
            "64bit": {
                "url": f"{REPO}/releases/download/v{version}/{ZIP.format(version=version)}",
                "hash": digest,
            }
        },
        "extract_dir": "Brevier",
        "bin": "bin\\brevier.exe",
        "shortcuts": [["bin\\brevier-ui.exe", "Brevier"]],
        "checkver": {"github": REPO},
        "autoupdate": {
            "architecture": {
                "64bit": {
                    "url": f"{REPO}/releases/download/v$version/"
                    + ZIP.format(version="$version")
                }
            },
            "hash": {"url": "$baseurl/SHA256SUMS"},
        },
    }


def main() -> int:
    if len(sys.argv) != 3:
        print(__doc__.strip().splitlines()[2].strip(), file=sys.stderr)
        return 2
    version, sums = sys.argv[1], Path(sys.argv[2])
    name = ZIP.format(version=version)
    digest = next(
        (
            line.split()[0]
            for line in sums.read_text().splitlines()
            if line.split()[1:] == [name]
        ),
        None,
    )
    if digest is None or len(digest) != 64:
        print(f"{sums}: нет суммы {name}", file=sys.stderr)
        return 1
    MANIFEST.parent.mkdir(exist_ok=True)
    MANIFEST.write_text(json.dumps(manifest(version, digest), indent=4) + "\n")
    print(f"{MANIFEST}: {version}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
