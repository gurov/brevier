#!/usr/bin/env python3
"""Строки интерфейса из кода → каталоги po/<язык>.po.

    po/update.py            собрать строки, обновить каталоги, сказать, что не переведено
    po/update.py --check    только сверить: код 1, если есть непереведённое,
                            лишнее или перевод потерял {имя}

Строка — английский текст в вызове `tr("…")`, `trc("контекст", "…")`,
`trn("…", "…", n)` или `marked("…")` в src/**/*.rs и в Kotlin телефона.
Ключ — ровно этот текст (`src/lang.rs`). Перевод, чьей строки в коде больше
нет, уходит в конец каталога с `#~` — пригодится, если строку лишь поправили.
"""

import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
SOURCES = [("src", "*.rs"), ("android/app/src/main/java", "*.kt")]
CALL = re.compile(r"(?<![\w])(trc|trn|tr|marked)\s*\(")
PLACEHOLDER = re.compile(r"\{[a-z_]+\}")


class Entry:
    def __init__(self, context, msgid, plural=None):
        self.context, self.msgid, self.plural = context, msgid, plural
        self.places = []

    @property
    def key(self):
        return (self.context, self.msgid)


def rust_literal(src, at):
    """Строковый литерал Rust с позиции `at` → (текст, конец) или None."""
    m = re.compile(r'r(#*)"').match(src, at)
    if m:
        close = '"' + m.group(1)
        end = src.index(close, m.end())
        return src[m.end():end], end + len(close)
    if src[at] != '"':
        return None
    out, i = [], at + 1
    while True:
        c = src[i]
        if c == '"':
            return "".join(out), i + 1
        if c != "\\":
            out.append(c)
            i += 1
            continue
        nxt = src[i + 1]
        if nxt == "\n":
            i += 2
            while src[i] in " \t\n\r":
                i += 1
            continue
        if nxt == "u":
            close = src.index("}", i)
            out.append(chr(int(src[i + 3:close], 16)))
            i = close + 1
            continue
        out.append({"n": "\n", "t": "\t", "r": "\r", "0": "\0"}.get(nxt, nxt))
        i += 2


def kotlin_literal(src, at):
    """Строка Kotlin (и сцепка литералов через `+`) → (текст, конец) или None."""
    parts, i = [], at
    while True:
        if src.startswith('"""', i):
            end = src.index('"""', i + 3)
            parts.append(src[i + 3:end])
            i = end + 3
        elif src[i] == '"':
            out, i = [], i + 1
            while src[i] != '"':
                if src[i] == "\\":
                    nxt = src[i + 1]
                    if nxt == "u":
                        out.append(chr(int(src[i + 2:i + 6], 16)))
                        i += 6
                        continue
                    out.append({"n": "\n", "t": "\t"}.get(nxt, nxt))
                    i += 2
                    continue
                if src[i] == "$" and re.match(r"[A-Za-z{]", src[i + 1]):
                    raise ValueError("шаблон $ в ключе перевода")
                out.append(src[i])
                i += 1
            parts.append("".join(out))
            i += 1
        else:
            return None
        m = re.compile(r"\s*\+\s*").match(src, i)
        if m and src[m.end()] == '"':
            i = m.end()
            continue
        return "".join(parts), i


def skip(src, i):
    while src[i] in " \t\r\n":
        i += 1
    return i


def collect():
    entries = {}
    problems = []
    for base, pattern in SOURCES:
        for path in sorted((ROOT / base).rglob(pattern)):
            src = path.read_text()
            rel = path.relative_to(ROOT)
            literal = rust_literal if path.suffix == ".rs" else kotlin_literal
            if path.suffix == ".rs":
                # Модуль тестов — не интерфейс.
                cut = src.find("#[cfg(test)]\nmod tests")
                if cut >= 0:
                    src = src[:cut]
                if path.name == "lang.rs":
                    continue
            for m in CALL.finditer(src):
                line = src.count("\n", 0, m.start()) + 1
                name = m.group(1)
                # `fn tr(`, `fun tr(` — определения, не вызовы.
                if re.search(r"\b(fn|fun)\s*$", src[max(0, m.start() - 8):m.start()]):
                    continue
                try:
                    args = []
                    i = skip(src, m.end())
                    for _ in range({"trc": 2, "trn": 2}.get(name, 1)):
                        got = literal(src, i)
                        if got is None:
                            break
                        args.append(got[0])
                        i = skip(src, got[1])
                        if src[i] == ",":
                            i = skip(src, i + 1)
                except (ValueError, IndexError) as error:
                    problems.append(f"{rel}:{line}: {error}")
                    continue
                if not args:
                    # Аргумент не литерал (константа, переменная): его строку
                    # отмечает `marked` там, где она написана.
                    continue
                if name == "trc":
                    if len(args) < 2:
                        problems.append(f"{rel}:{line}: trc без строки")
                        continue
                    entry = Entry(args[0], args[1])
                elif name == "trn":
                    if len(args) < 2:
                        problems.append(f"{rel}:{line}: trn без второй формы")
                        continue
                    entry = Entry(None, args[0], args[1])
                else:
                    entry = Entry(None, args[0])
                entry = entries.setdefault(entry.key, entry)
                # Без номера строки: иначе каждая правка кода двигала бы каталог.
                if str(rel) not in entry.places:
                    entry.places.append(str(rel))
    return list(entries.values()), problems


def unquote(s):
    s = s.strip()[1:-1]
    out, i = [], 0
    while i < len(s):
        if s[i] == "\\" and i + 1 < len(s):
            out.append({"n": "\n", "t": "\t"}.get(s[i + 1], s[i + 1]))
            i += 2
        else:
            out.append(s[i])
            i += 1
    return "".join(out)


def read_po(path):
    """Каталог → {(контекст, msgid): {forms, fuzzy, comments}} и шапка."""
    if not path.exists():
        return {}, None
    catalog, header, cur, field = {}, None, None, None
    comments = []

    def done():
        nonlocal cur, header
        if cur is None:
            return
        if cur["id"] == "" and cur["ctx"] is None:
            header = cur
        else:
            catalog[(cur["ctx"], cur["id"])] = cur
        cur = None

    for raw in path.read_text().splitlines():
        line = raw.strip()
        obsolete = line.startswith("#~")
        if obsolete:
            line = line[2:].strip()
        if not line:
            continue
        if line.startswith("#"):
            if cur is not None and field and field.startswith("msgstr"):
                done()
            comments.append(line)
            continue
        m = re.match(r'(msgctxt|msgid_plural|msgid|msgstr(?:\[\d+\])?)\s+(".*")$', line)
        if m:
            kw, value = m.group(1), unquote(m.group(2))
            if kw in ("msgctxt", "msgid") and cur is not None and field and field.startswith("msgstr"):
                done()
            if cur is None:
                cur = {"ctx": None, "id": "", "plural": None, "forms": {}, "comments": comments}
                comments = []
            field = kw
        elif line.startswith('"') and cur is not None:
            value = unquote(line)
        else:
            continue
        if field == "msgctxt":
            cur["ctx"] = (cur["ctx"] or "") + value
        elif field == "msgid":
            cur["id"] += value
        elif field == "msgid_plural":
            cur["plural"] = (cur["plural"] or "") + value
        else:
            n = int(field[7:-1]) if "[" in field else 0
            cur["forms"][n] = cur["forms"].get(n, "") + value
    done()
    for item in catalog.values():
        item["fuzzy"] = any(c.startswith("#,") and "fuzzy" in c for c in item["comments"])
        item["translator"] = [c for c in item["comments"] if c.startswith("# ")]
    return catalog, header


def quote(text):
    esc = text.replace("\\", "\\\\").replace('"', '\\"').replace("\t", "\\t")
    lines = esc.split("\n")
    pieces = [line + "\\n" for line in lines[:-1]] + ([lines[-1]] if lines[-1] else [])
    if len(pieces) <= 1 and len(esc) < 70:
        return f'"{pieces[0] if pieces else ""}"'
    return '""\n' + "\n".join(f'"{p}"' for p in pieces)


def write_po(path, header_lines, entries, catalog, nforms):
    out = header_lines[:]
    seen = set()
    for e in entries:
        old = catalog.get(e.key)
        seen.add(e.key)
        out.append("")
        if old:
            out.extend(old["translator"])
        out.extend(f"#: {place}" for place in e.places)
        if old and old["fuzzy"]:
            out.append("#, fuzzy")
        if e.context is not None:
            out.append(f"msgctxt {quote(e.context)}")
        out.append(f"msgid {quote(e.msgid)}")
        forms = old["forms"] if old else {}
        if e.plural is not None:
            out.append(f"msgid_plural {quote(e.plural)}")
            for n in range(nforms):
                out.append(f"msgstr[{n}] {quote(forms.get(n, ''))}")
        else:
            out.append(f"msgstr {quote(forms.get(0, ''))}")
    for key, old in catalog.items():
        if key in seen or not any(old["forms"].values()):
            continue
        out.append("")
        lines = []
        if key[0] is not None:
            lines.append(f"msgctxt {quote(key[0])}")
        lines.append(f"msgid {quote(key[1])}")
        if old["plural"] is not None:
            lines.append(f"msgid_plural {quote(old['plural'])}")
            for n, form in sorted(old["forms"].items()):
                lines.append(f"msgstr[{n}] {quote(form)}")
        else:
            lines.append(f"msgstr {quote(old['forms'].get(0, ''))}")
        out.extend("#~ " + line for text in lines for line in text.split("\n"))
    path.write_text("\n".join(out) + "\n")


def main():
    check = "--check" in sys.argv[1:]
    entries, problems = collect()
    for problem in problems:
        print(problem, file=sys.stderr)
    bad = bool(problems)
    pot = ROOT / "po" / "brevier.pot"
    if not check:
        header = [
            "# Строки интерфейса Brevier. Собирает po/update.py — руками не править.",
            'msgid ""',
            'msgstr ""',
            '"MIME-Version: 1.0\\n"',
            '"Content-Type: text/plain; charset=UTF-8\\n"',
            '"Content-Transfer-Encoding: 8bit\\n"',
        ]
        write_po(pot, header, entries, {}, 2)
    # Android 13+ предлагает язык приложения только из своего списка.
    android = (ROOT / "android/app/src/main/res/xml/locales_config.xml").read_text()
    for path in sorted((ROOT / "po").glob("*.po")):
        if f'android:name="{path.stem}"' not in android:
            print(f"{path.name}: языка нет в locales_config.xml телефона", file=sys.stderr)
            bad = True
    for path in sorted((ROOT / "po").glob("*.po")):
        catalog, header = read_po(path)
        text = path.read_text()
        nforms = int(re.search(r"nplurals=(\d+)", text).group(1))
        head = text.split("\n\n", 1)[0].splitlines()
        missing, broken = [], []
        for e in entries:
            old = catalog.get(e.key)
            forms = old["forms"] if old else {}
            wanted = nforms if e.plural is not None else 1
            if not old or old["fuzzy"] or any(not forms.get(n) for n in range(wanted)):
                missing.append(e)
                continue
            need = set(PLACEHOLDER.findall(e.msgid)) | set(PLACEHOLDER.findall(e.plural or ""))
            for n in range(wanted):
                if set(PLACEHOLDER.findall(forms[n])) - need or (
                    e.plural is None and need - set(PLACEHOLDER.findall(forms[n]))
                ):
                    broken.append(f"{path.name}: {e.msgid[:60]!r} — {{имена}} не те")
                    break
        obsolete = [k for k in catalog if k not in {e.key for e in entries}]
        print(f"{path.name}: строк {len(entries)}, без перевода {len(missing)}, "
              f"лишних {len(obsolete)}")
        for line in broken:
            print("  " + line)
        if check:
            for e in missing[:40]:
                print(f"  нет перевода: {e.places[0]}: {e.msgid[:70]!r}")
            bad = bad or bool(missing or broken or obsolete)
        else:
            write_po(path, head, entries, catalog, nforms)
            bad = bad or bool(broken)
    sys.exit(1 if bad else 0)


if __name__ == "__main__":
    main()
