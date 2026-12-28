# Building Foxy Noita Co-op

## Verify a download

Use a trusted checkout of the source and a separate download directory. Put `foxy-release-v2.txt` and either platform ZIP in that directory. The downloaded files do not supply the trust key. Python 3.9 or later and the `cryptography` package are needed. On Windows replace `python3` with `py -3`.

```sh
python3 -m pip install cryptography
python3 -B tools/verify_update.py "downloads" --tag v5.4.2-test
```

The SHA-256 of the public verification key is `e35a1b051a6932d071a84513f4f3badd8cb14aa12b72a1a088591353eabf98c2`. Compare it with a previously trusted copy before relying on it. The pinned `--tag` protects against picking up a different correctly signed version. For a second check, `--all` requires all the assets listed by `SHA256SUMS`, and nothing else in that directory. GitHub’s automatically generated source archives are separate.

## Local build

The reference build host is x86-64 Linux. The Windows application is a cross-build. The Noita bridge is a 32-bit Windows DLL on **both** platforms. The public builder never starts Steam, writes to the game or uses a signing key.

- Use Python 3.11+, Cargo and Rust with the 2024 edition. The release work used Rust 1.100.1. Install the Rust standard libraries for `i686-pc-windows-gnu` and, for the Windows launcher and proxy, `x86_64-pc-windows-gnu`.
- Provide GCC, G++, CMake, pkg-config, ALSA, Opus, X11/XCB and Wayland development files. Install MinGW-w64 i686 GCC with binutils and the x86-64 C/C++ toolchain including windres for Windows. Put the appropriate executables on PATH. Cargo uses each package's checked-in lockfile.
- A source checkout omits executable game files and separately licensed runtime resources. They are unnecessary for compiling the bridge. The first Cargo build downloads crates unless an offline cache is available.

```sh
rustup target add i686-pc-windows-gnu x86_64-pc-windows-gnu
python3 -B tools/build_public.py both
```

The other targets are `native`, `Windows` and `Linux`. Pass `--offline` for a populated Cargo cache. The helper uses a temporary source copy, compiles `ewext` first, regenerates the integrity table from the DLL and the pinned dependency hashes, then builds the launcher and proxy. The original checkout stays intact. The outputs are `artifacts/Windows-Foxy-Noita-Coop-dev` and `artifacts/Linux-Foxy-Noita-Coop-dev`. Move an old developer output aside before rebuilding. Pass `--verify-only` to a built starter to check that local folder. A local build links against the build host's libraries. Its compatibility floor can differ from the official Linux ZIP.

A non-default cross toolchain may supply `FOXY_NATIVE_RUSTC`, `FOXY_NATIVE_SYSROOT` and `FOXY_WINDOWS_RUSTC`. For MinGW the helper also honors target-specific `CC_...`, `AR_...` and Cargo linker settings. Do not mix standard libraries from a different Rust compiler.

### Local runtime and tests

Use [the installation instructions](docs/INSTALL_EN.md) for a legally obtained compatible runtime. For development, the following commands import only files whose hashes match `src/update/dependencies.sha256`. The directories are ignored by Git. Never include these imported files in your source archive.

```sh
python3 -B tools/import_runtime.py --source "/path/to/compatible-ew" --platform both
python3 -B tools/import_runtime.py --check --platform both
python3 -B -m unittest discover -s tools -p 'test_*.py'
cargo test --locked --manifest-path src/launcher/Cargo.toml
cargo test --locked --manifest-path src/ewext/Cargo.toml --lib
LD_LIBRARY_PATH="$PWD/Linux-x86_64" cargo test --locked --manifest-path src/noita_proxy/Cargo.toml --lib -- --test-threads=1
```

For a developer launcher, pass the path to the imported tree via `--runtime-dir` or use the same local prerequisite layout as the release. Physical co-op tests require legitimate installations and separate test profiles. Use disposable profiles for changes to network and inventory behavior.

### Provenance

The root launcher verifies the signed build record and each managed file. `foxy-release-v2.txt` authenticates the platform ZIP and the per-file index. The index covers individual sizes, SHA-256 hashes, paths, component archives and optional binary differences. `FOXY-BUILD.txt` authenticates component versions and the inventory excluding its own row. This avoids changing two executables for every small Lua edit. The bootstrap launches a verified versioned executable after exit so an open Windows executable is never overwritten.

Development kits retain their compiled-in game manifest and have no publisher signature. Keep them separate from release folders. Original licenses, component attributions and the upstream revision are in [NOTICE](NOTICE.txt) and [the licenses directory](reference/licenses). The published platform archives also include linked dependency notices, including source material supplied under its original terms.
