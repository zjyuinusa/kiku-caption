#!/usr/bin/env bash
# Downloads the prebuilt sherpa-onnx shared C API runtime that kiku-sherpa loads at run time
# (libloading, no build-time linking) into tools/sherpa-onnx/.
#   scripts/fetch-sherpa-onnx.sh            # platform of this machine (Windows x64 by default)
#   scripts/fetch-sherpa-onnx.sh linux-x64  # or osx-arm64 / osx-x64
#
# The version must match kiku_sherpa::SHERPA_ONNX_VERSION: the C structs are declared by hand
# for exactly this version, and the crate refuses any other library at load time.
#
# Windows uses the "MT" (static CRT) build: its sherpa-onnx-c-api.dll depends only on
# onnxruntime.dll and system DLLs, so no Visual C++ redistributable is needed. The archive is
# verified against its SHA-256 and then deleted; only the runtime libraries are kept.
#
# Packages include TTS (no `-no-tts` in the name). Captions, VAD and speaker labels keep working;
# an older no-tts library of the same version still loads, but creating a TTS engine returns NULL.
set -euo pipefail

version="2.0.4"
repo="$(cd "$(dirname "$0")/.." && pwd)"
dest="$repo/tools/sherpa-onnx"

platform="${1:-}"
if [[ -z "$platform" ]]; then
  case "$(uname -s)" in
    MINGW*|MSYS*|CYGWIN*) platform="win-x64" ;;
    Linux) platform="linux-x64" ;;
    Darwin) [[ "$(uname -m)" == "arm64" ]] && platform="osx-arm64" || platform="osx-x64" ;;
    *) echo "unsupported platform: $(uname -s)" >&2; exit 1 ;;
  esac
fi

# name|sha256|files to keep (globs relative to the archive's lib/ directory)
case "$platform" in
  win-x64)
    name="sherpa-onnx-v$version-win-x64-shared-MT-Release-lib"
    sha="895a0160132486804490370626028fc97eac9c2fa3fcf6284b838ebbe4d15050"
    keep=("sherpa-onnx-c-api.dll" "onnxruntime.dll") ;;
  linux-x64)
    name="sherpa-onnx-v$version-linux-x64-shared-lib"
    sha="aa6c181dc00285bb56ad0c9d7dcce77e536d44e265f96cb87da29cc8761ab242"
    keep=("libsherpa-onnx-c-api.so" "libonnxruntime*.so*") ;;
  osx-arm64)
    name="sherpa-onnx-v$version-osx-arm64-shared-lib"
    sha="9a4eed2cc5315d1de1edd5bba8c826605f1c2e319410c50c900f1b5df172751c"
    keep=("libsherpa-onnx-c-api.dylib" "libonnxruntime*.dylib") ;;
  osx-x64)
    name="sherpa-onnx-v$version-osx-x64-shared-lib"
    sha="eeec93f462987619adfa83799fecf81c7a919566909948f2bbfc241fba706397"
    keep=("libsherpa-onnx-c-api.dylib" "libonnxruntime*.dylib") ;;
  *) echo "unknown platform '$platform' (win-x64, linux-x64, osx-arm64, osx-x64)" >&2; exit 1 ;;
esac

url="https://github.com/k2-fsa/sherpa-onnx/releases/download/v$version/$name.tar.bz2"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

echo "downloading $url"
curl -fL --retry 3 -o "$work/archive.tar.bz2" "$url"

actual="$(sha256sum "$work/archive.tar.bz2" | cut -d' ' -f1)"
if [[ "$actual" != "$sha" ]]; then
  echo "SHA-256 mismatch for $name.tar.bz2: expected $sha, got $actual" >&2
  exit 1
fi

mkdir -p "$work/x"
tar -xjf "$work/archive.tar.bz2" -C "$work/x"
rm -f "$work/archive.tar.bz2"

mkdir -p "$dest"
shopt -s nullglob
for pattern in "${keep[@]}"; do
  matches=("$work/x/$name/lib/"$pattern)
  if [[ ${#matches[@]} -eq 0 ]]; then
    echo "missing $pattern in $name" >&2
    exit 1
  fi
  for f in "${matches[@]}"; do
    cp -P "$f" "$dest/"
    echo "  $(basename "$f")"
  done
done
echo "sherpa-onnx $version ($platform) -> $dest"
