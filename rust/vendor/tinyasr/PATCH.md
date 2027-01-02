# Vendored tinyasr (KikuCaption)

Source: https://github.com/dkaraush/tinyasr at `c2e03f26442ab2e4b9e14c3919a85eede2f86d84`,
Apache-2.0 (see `LICENSE`). Only `src/`, `include/`, `Cargo.toml`, `README.md` and `LICENSE` are
copied; the models and the web demo are not. One addition, nothing else is changed:

- `src/file.rs`, `src/lib.rs`: `Transcription::preview()` and `PREVIEW_SECONDS`. Live captions decode
  the open sentence again and again. Upstream's iterator also asks the end-of-turn head at every pause
  and at the end of the audio, and each question is one more encoder pass. Live text does not need the
  answer, so `preview()` runs one full-context pass and leaves out the closing full stop or "...".
  Final captions still use the unchanged upstream path.
