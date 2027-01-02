# Vendored fxtranslate 0.5.1 (KikuCaption)

Source: crates.io `fxtranslate` 0.5.1 by Greg Tatum (https://github.com/gregtatum/translations),
MPL-2.0 (see `LICENSE`). Three local Windows GNU (MinGW/UCRT64) build fixes and one decoding fix:

- `src/gemmology_shim.cpp`: MinGW has no `std::aligned_alloc`, so the C++ SIMD shim failed to
  compile and `build.rs` silently fell back to the scalar kernel. `aligned()` now over-allocates
  with `std::malloc` and rounds the pointer up (keeping the malloc base before it), and the
  matching frees use `aligned_free()`. Everything else in the file is byte-for-byte upstream.
- `build.rs`: on `target_env = "gnu"` adds `-Wa,-muse-unaligned-vector-move`, because 64-bit
  Windows only guarantees 16-byte stack alignment (GCC bug 54412) and the AVX2 kernel must not
  use aligned vector moves on stack slots.
- `build.rs`: on `target_env = "gnu"` links libstdc++ statically, so the app does not need
  `libstdc++-6.dll`, which ordinary PCs do not have.
- `src/spm.rs`: `decode()` joins `<0xNN>` byte pieces back into characters. Upstream printed them
  literally, so a rare character such as 蚯 showed up as `<0xE8><0x9A><0xAF>`.

Used with `default-features = false, features = ["fast"]`; the `download` / `net` features stay
off, so the crate never opens a network connection. Build with `FXTRANSLATE_REQUIRE_SIMD=1`
(`scripts/cargo-ucrt.sh` sets it) so a missing SIMD kernel fails the build instead of silently
using the scalar fallback.
