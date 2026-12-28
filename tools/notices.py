#!/usr/bin/env python3
"""Inventory offline dependencies for each target's actual normal/build closure."""
import argparse
import hashlib
import os
from pathlib import Path
import re
import subprocess
import tarfile
import tempfile
import tomllib
import xml.etree.ElementTree as ET

ROOT=Path(__file__).resolve().parents[1]
OUT=ROOT/"artifacts/notices"
SOURCE=ROOT/"artifacts/cargo/registry/src"
TARGETS={"Linux":"x86_64-unknown-linux-gnu","Windows":"x86_64-pc-windows-gnu"}
REGISTRY="registry+https://github.com/rust-lang/crates.io-index"
LOCAL={"noita_proxy","shared","tangled","noita_api","noita_api_macro","ewext","foxy-start"}
FONTS={
    "NotoSans-Regular.ttf":"3be6b371cef19ed6add589bd106444ab74c9793bc812d3159298b73d00ee011c",
    "NotoSansJP-Light.ttf":"02615606ea052e945d8c0206cd29e7a8b953210a5b77e71344b7e296ab5c7fc0",
    "NotoSansKR-Light.ttf":"2facde0a9a6ed1f3425fd656d4482ad1abe88e55efab8b85906db4889367f13b",
    "NotoSansSChinese-Light.ttf":"202c570e33d328da604f8280f92f89c96c26861b6f411d46869eb5369577be7e",
}


def noto_notice():
    proxy=ROOT/"src/noita_proxy"
    embedded=set(re.findall(r'include_bytes!\(\s*"\.\./assets/font/([\w.-]+\.[ot]tf)"\s*\)',
                            (proxy/"src/app.rs").read_text()))
    if embedded!=set(FONTS):
        raise ValueError("Review embedded fonts and their licenses")
    for name,expected in FONTS.items():
        file=proxy/"assets/font"/name
        if file.is_symlink() or hashlib.sha256(file.read_bytes()).hexdigest()!=expected:
            raise ValueError(f"Unreviewed font: {name}")
    path=ROOT/"reference/licenses/NOTO.txt"
    if path.is_symlink() or hashlib.sha256(path.read_bytes()).hexdigest()!="83044fbb3afbf8a474a64396efdf90abd2be2df343ef73e4ab69bb532a172d2d":
        raise ValueError("Invalid Noto attribution or license text")
    return path.read_text()


def deps(package,target):
    manifest=ROOT/"src"/package/"Cargo.toml"
    lock=tomllib.loads(manifest.with_name("Cargo.lock").read_text())["package"]
    checksums={(p["name"],p["version"]):p["checksum"] for p in lock if p.get("source")==REGISTRY}
    lines=subprocess.check_output(["cargo","tree","--locked","--offline","--manifest-path",str(manifest),
        "--target",target,"--edges","normal,build","--prefix","none","--format","{p}"],
        text=True,env={**os.environ,"CARGO_HOME":str(SOURCE.parents[1])})
    for line in lines.splitlines():
        name,version,*extra=line.split()
        if "(/" in line:
            if name not in LOCAL or "("+str(ROOT)+"/src/" not in line:
                raise ValueError("Unreviewed path dependency")
            continue
        if not version.startswith("v") or set(extra)-{"(*)","(proc-macro)"}:
            raise ValueError("Expected locked crates.io dependency")
        pair=(name,version[1:])
        if pair not in checksums:
            raise ValueError("No matching crates.io checksum in Cargo.lock")
        yield pair,checksums[pair]


def verify_crate(root,sha):
    """Verify the exact source offered to recipients. Never extract an archive."""
    crate=root.parents[2]/"cache"/root.parent.name/(root.name+".crate")
    if root.is_symlink() or crate.is_symlink() or hashlib.sha256(crate.read_bytes()).hexdigest()!=sha:
        raise ValueError(f"Unexpected crate digest: {root.name}")
    checked=set()
    with tarfile.open(crate,"r|gz") as archive:
        for item in archive:
            path=Path(item.name)
            if (not item.isfile() or path.parts[0]!=root.name or ".." in path.parts
                    or path in checked or item.size>64*1024*1024):
                raise ValueError(f"Unexpected entry in {root.name}")
            src=root.parent/path
            if src.is_symlink() or not src.resolve().is_relative_to(root) or src.read_bytes()!=archive.extractfile(item).read():
                raise ValueError(f"Modified dependency: {root.name}")
            checked.add(path)
    if not checked or any(p.is_symlink() or (p.is_file() and p!=root/".cargo-ok"
                          and p.relative_to(root.parent) not in checked) for p in root.rglob("*")):
        raise ValueError(f"Unexpected source tree: {root.name}")


def notice_paths(root):
    paths=set()
    meta=tomllib.loads((root/"Cargo.toml").read_text())["package"]
    if "license-file" in meta:
        p=(root/meta["license-file"]).resolve()
        if p.is_relative_to(root) and p.is_file():
            paths.add(p)
    for p in root.iterdir():
        if re.fullmatch(r"(licen[cs]es?|notices?|copying|unlicen[cs]e|copyright|authors)([-_.].*)?",p.name,re.I):
            if p.is_file():
                paths.add(p)
            elif p.is_dir():
                paths.update(i for i in p.rglob("*") if i.is_file())
    for sub in ("fonts","vendor","src","lib","third_party","opus"):
        for p in (root/sub).rglob("*"):
            if p.is_file() and ((sub=="fonts" and p.suffix.lower()==".txt")
                                or re.fullmatch(r"(licen[cs]e|notice|copying|ofl|copyright)([-_.].*)?",p.name,re.I)):
                paths.add(p)
    if meta["name"]=="audiopus_sys":
        paths.add(root/"opus/AUTHORS")
    if meta["name"]=="wayland-protocols":
        paths.add(root/"protocols/COPYING")
    if meta["name"]=="wayland-protocols-plasma":
        for license_id in ("BSD-3-Clause","MIT","MIT-CMU","LGPL-2.1-or-later"):
            paths.add(root/"plasma-wayland-protocols/LICENSES"/(license_id+".txt"))
    for p in paths:
        if p.is_symlink() or not p.resolve().is_relative_to(root) or p.stat().st_size>1000000:
            raise ValueError(f"Invalid notice: {p.name}")
    return meta,sorted(paths)


def license_choice(name,version,declared):
    """Keep simultaneous obligations, explicitly choose permissive alternatives."""
    simultaneous={
        "Apache-2.0 AND MIT": "Apache-2.0 AND MIT",
        "Apache-2.0 AND ISC": "Apache-2.0 AND ISC",
        "(MIT OR Apache-2.0) AND Unicode-3.0": "Apache-2.0 AND Unicode-3.0",
        "(MIT OR Apache-2.0) AND OFL-1.1 AND Ubuntu-font-1.0": "Apache-2.0 AND OFL-1.1 AND Ubuntu-font-1.0",
    }
    if declared in simultaneous:
        return simultaneous[declared]
    if (name,version,declared)==("option-ext","0.2.0","MPL-2.0"):
        return declared
    alternatives={p.strip() for p in re.split(r" OR |/",declared)}
    for candidate in ("Apache-2.0","MIT","ISC","Unicode-3.0","CDLA-Permissive-2.0",
                      "BSL-1.0","Zlib","BSD-3-Clause"):
        if candidate in alternatives and " AND " not in declared:
            return candidate
    raise ValueError(f"Unreviewed license: {name} {version}")


def source_entry(path,root,ref):
    data=path.read_bytes()
    return (f"  SOURCE {path.relative_to(root)} | {len(data)} bytes | SHA256 "
            f"{hashlib.sha256(data).hexdigest()} {ref(data.decode('utf-8'))}")


def source_notices(name,root,ref):
    if name=="option-ext":
        yield "  MPL 2.0 source form, unchanged. LICENSE.txt applies to these files."
        for path in ("Cargo.toml","Cargo.toml.orig","README.md","src/lib.rs","src/impl.rs"):
            yield source_entry(root/path,root,ref)
    # Rust bindings are MIT, but the XML input carries separate copyrights.
    # Keep notices for the full input set, including unused interfaces.
    if name=="wayland-client" or name.startswith("wayland-protocols"):
        xmls=sorted(root.rglob("*.xml"))
        if not xmls:
            raise ValueError("Missing Wayland declarations")
        for path in xmls:
            text=ET.parse(path).getroot().findtext("copyright","").strip()
            if not text:
                if path.name not in ("pointer-gestures-unstable-v1.xml","fullscreen-shell.xml"):
                    raise ValueError("Review Wayland file without a copyright element")
                continue
            spdx=re.search(r"SPDX-License-Identifier:\s*([^\r\n]+)",text)
            if spdx and spdx[1].strip()=="LGPL-2.1-or-later":
                yield source_entry(path,root,ref)
            else:
                if spdx and spdx[1].strip() not in ("MIT","MIT-CMU","BSD-3-Clause"):
                    raise ValueError("Review new Wayland protocol license")
                yield f"  Protocol notice {path.relative_to(root)} {ref(text)}"


def collect(target):
    packages={}
    hashes={}
    for project,arch in [("noita_proxy",target),("launcher",target),("ewext","i686-pc-windows-gnu")]:
        for pair,sha in deps(project,arch):
            if hashes.setdefault(pair,sha)!=sha:
                raise ValueError("Inconsistent crate digests across projects")
            packages.setdefault(pair,set()).add(project)
    for (name,version),used in sorted(packages.items()):
        roots=list(SOURCE.glob(f"*/{name}-{version}"))
        if len(roots)!=1:
            raise ValueError(f"Expected single source for {name} {version}")
        root=roots[0]
        verify_crate(root,hashes[name,version])
        meta,files=notice_paths(root)
        if meta["name"]!=name or meta["version"]!=version:
            raise ValueError("Cargo metadata mismatch")
        yield name,version,used,meta,root,files,hashes[name,version]


SUPPLEMENTS={
    "iced-x86-1.21.0": "93a47598376fd3f276b631e75149340087153c6ff1635a53c5790249e9124e2d",
    "clipboard-win-5.4.1": "c9bff75738922193e67fa726fa225535870d2aa1059f91452c411736284ad566",
}


def supplement(name, version, meta):
    key=f"{name}-{version}"
    if key in SUPPLEMENTS:
        f=ROOT/"reference/licenses"/(key+".txt")
        if f.is_symlink() or hashlib.sha256(f.read_bytes()).hexdigest()!=SUPPLEMENTS[key]:
            raise ValueError(f"Bad upstream text for {key}")
        return f.name,f.read_text()
    if key=="realfft-3.5.0" and meta.get("license")=="MIT":
        author=meta["authors"][0].split(" <")[0]
        if author!="HEnquist":
            raise ValueError("Check RealFFT attribution")
        terms=(ROOT/"LICENSE-MIT").read_text().split("Permission is hereby granted,",1)[1]
        return "MIT (declared by project, standard terms)", (
            "MIT License\n\nCopyright (c) "+author+"\n\nPermission is hereby granted,"+terms)
    # A missing separate file only defaults to Apache when it is offered as
    # a standalone choice and the complete expression was reviewed.
    if meta.get("license") in ("MIT OR Apache-2.0","Apache-2.0 OR MIT","Apache-2.0",
                              "Apache-2.0/MIT","MIT/Apache-2.0","MIT / Apache-2.0"):
        return "EW/LICENSE-APACHE",(ROOT/"LICENSE-APACHE").read_text()
    raise ValueError(f"Missing terms for {key}, {meta.get('license')}")


def runtime_notices():
    dist=Path(os.environ["FOXY_WIN_ROOT"])
    r=dist/"sysroot/share/doc/rust"
    docs={"Rust 1.100.1 standard library, original copyright report":r/"COPYRIGHT-library.html",
          "MinGW-w64 i686 Debian copyright":ROOT/"artifacts/mingw32/usr/share/doc/mingw-w64-i686-dev/copyright"}
    for sub in ("i686-w64-mingw32","x86_64-w64-mingw32"):
        d=dist/"toolchain/mingw"/sub/"share/mingw32"
        for name in ("COPYING.MinGW-w64-runtime.txt","COPYING.winpthreads.txt"):
            docs[sub+" "+name]=d/name
    for name in ("MIT","Apache-2.0","GCC-exception-3.1","GPL-3.0-or-later","LLVM-exception",
                 "ISC","BSD-2-Clause","NCSA","Unicode-3.0"):
        docs["Rust toolchain "+name]=r/"licenses"/(name+".txt")
    for key,path in docs.items():
        data=path.read_text()
        if len(data)<64 or len(data)>4_000_000 or path.is_symlink():
            raise ValueError(f"Invalid toolchain notice for {key}")
        yield key,data


def render(platform):
    texts={}
    def ref(data):
        if not data.strip() or "\0" in data:
            raise ValueError("Empty or binary license")
        digest=hashlib.sha256(data.encode()).hexdigest()[:20]
        if texts.setdefault(digest,data)!=data:
            raise ValueError("Ambiguous notice id")
        return "["+digest+"]"

    index=[(ROOT/"reference/licenses/COMPONENTS.txt").read_text().rstrip(),"",
           "Embedded Noto fonts and full Open Font License "+ref(noto_notice()),
           "CARGO DEPENDENCIES / "+platform,
           "Normal and build dependencies for the proxy, starter and Windows i686 game extension.",
           "This inclusive list also names build-time tools. Identical texts have one reference below.",
           "The URL and SHA256 identify each unmodified crate. Source copies marked SOURCE appear",
           "in TEXTS below. Save the indicated number of UTF-8 bytes after the reference line,",
           "without converting line endings. Check the SHA256 for the individual file.",
           "License choices below concern this distribution. Original offers remain in force.",
           "The full Apache License 2.0 is in EW/LICENSE-APACHE.",""]
    if platform=="Linux":
        index.extend(["Wayland XML notices apply to protocol declarations separately from Rust bindings.",
                      "The LGPL-2.1-or-later XML inputs are included verbatim. See wayland-protocols-plasma",
                      "for the license. You may replace these inputs, regenerate and relink the bindings,",
                      "and reverse engineer for debugging those changes. See the matching source release",
                      "for build instructions.",""])
    count=0
    for name,version,used,meta,directory,files,sha in collect(TARGETS[platform]):
        count+=1
        declared=meta.get("license") or meta.get("license-file")
        if not declared:
            raise ValueError(f"No license declaration for {name} {version}")
        index.append(f"{name} {version}  |  {declared}  |  {', '.join(sorted(used))}")
        index.append(f"  Applied: {license_choice(name,version,declared)}")
        index.append(f"  https://crates.io/api/v1/crates/{name}/{version}/download")
        index.append(f"  Crate SHA256 {sha}")
        if meta.get("authors"):
            index.append("  "+", ".join(meta["authors"]))
        if files:
            for path in files:
                index.append(f"  {path.relative_to(directory)} {ref(path.read_text())}")
        else:
            title,data=supplement(name,version,meta)
            index.append(f"  {title} {ref(data)}")
        index.extend(source_notices(name,directory,ref))
        index.append("")
    index.append("RUNTIME AND TOOLCHAIN NOTICES")
    index.append("The upstream Rust report includes other targets and tools, not all linked here.")
    for title,data in runtime_notices():
        index.append(f"{title} {ref(data)}")
    index.append("\nTEXTS")
    for number,data in sorted(texts.items()):
        index.extend(["","["+number+"]",data])
    output="\n".join(index)+"\n"
    if str(ROOT) in output or "/home/" in output:
        raise ValueError("Build path must not enter packaged notices")
    markers=["fonts/OFL.txt","fonts/UFL.txt","fonts/Hack-Regular.txt",
                   "fonts/emoji-icon-font-mit-license.txt","opus/COPYING",
                   "Mozilla Public License Version 2.0","/option-ext/0.2.0/download",
                   "MinGW-w64 runtime licensing","iced-x86-1.21.0.txt","SOURCE src/impl.rs"]
    if platform=="Linux":
        markers.extend(("protocols/COPYING","LICENSES/LGPL-2.1-or-later.txt","/blur.xml |"))
    for needle in markers:
        if needle not in output:
            raise ValueError(f"Missing notice marker {needle}")
    return count,len(texts),output.encode("utf-8")


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check",action="store_true",help="Verify generated notices without changing them")
    args=parser.parse_args()
    for platform in TARGETS:
        count,unique,data=render(platform)
        folder=OUT/platform
        target=folder/"THIRD-PARTY.txt"
        if args.check:
            if target.is_symlink() or target.read_bytes()!=data:
                raise ValueError(f"Outdated notices for {platform}")
        else:
            folder.mkdir(parents=True,exist_ok=True)
            with tempfile.TemporaryDirectory(dir=folder) as temp:
                staged=Path(temp)/target.name
                staged.write_bytes(data)
                staged.replace(target)
        print(platform,count,"packages",unique,"texts",len(data),"bytes",hashlib.sha256(data).hexdigest())


if __name__=="__main__":
    main()
