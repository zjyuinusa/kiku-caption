# Vendored fxtranslate 0.5.1 (KikuCaption)

Source: crates.io `fxtranslate` 0.5.1 by Greg Tatum (https://github.com/gregtatum/translations),
MPL-2.0 (see `LICENSE`). Unmodified except for one local fix in `src/gemmology_shim.cpp`:

- On Windows GNU (MinGW/UCRT64) `std::aligned_alloc` does not exist, so the C++ SIMD shim
  failed to compile and `build.rs` silently fell back to the scalar kernel. `aligned()` now
  over-allocates and rounds the pointer up, and the matching frees use `aligned_free()`.
  Behaviour on platforms with `std::aligned_alloc` is unchanged.

Used with `default-features = false, features = ["fast"]`; the `download` / `net` features
stay off, so the crate never opens a network connection.
