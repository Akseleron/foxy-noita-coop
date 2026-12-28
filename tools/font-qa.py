#!/usr/bin/env python3
"""Check glyph coverage of every locale using only fonts embedded by the proxy."""
from pathlib import Path
import re
from fontTools.ttLib import TTFont


root=Path(__file__).resolve().parents[1]/"src/noita_proxy"
assets=root/"assets"
files=set(re.findall(r'include_bytes!\(\s*"\.\./assets/font/([\w.-]+\.ttf)"\s*\)',
                     (root/"src/app.rs").read_text()))
assert files=={"NotoSans-Regular.ttf","NotoSansJP-Light.ttf","NotoSansSChinese-Light.ttf","NotoSansKR-Light.ttf"}
points=set()
for name in sorted(files):
    with TTFont(assets/"font"/name) as font:
        license_info=font["name"].getDebugName(13) or ""
        assert ("SIL Open Font License" in license_info or "Apache License" in license_info), name
        points.update(font.getBestCmap())
languages=sorted((assets/"lang").glob("*/main.ftl"))
assert len(languages)>=9
for language in languages:
    need={ord(ch) for ch in language.read_text() if ord(ch)>32}
    missing=need-points
    assert not missing, (language,sorted(missing))
    print(language.parent.name,len(need))


def messages(locale):
    text=(assets/"lang"/locale/"main.ftl").read_text()
    rows=re.findall(r"^([\w-]+)\s*=\s*(.*)$",text,re.M)
    keys={k:sorted(re.findall(r"\$(\w+)",v)) for k,v in rows}
    assert len(rows)==len(keys), f"Duplicate key in {locale}"
    return keys


en=messages("en-US")
ru=messages("ru-RU")
assert en==ru, sorted(en.keys() ^ ru.keys()) or "Argument mismatch"
calls=set()
for path in (root/"src").rglob("*.rs"):
    calls.update(re.findall(r'\btr(?:_a)?\(\s*"([\w-]+)"',path.read_text()))
assert calls <= ru.keys(), sorted(calls - ru.keys())
print(f"EN/RU keys and arguments match ({len(en)} messages)")
