# KikuCaption

[简体中文](README.md) | English

KikuCaption is a local meeting recorder and real-time caption tool for Windows 11. It is built for Microsoft Teams calls, online training, technical briefings and local media playback.

It records the screen, system audio and the microphone at the same time. Live captions come from one of two engines:

- **Local models (default).** Recognition runs on this PC and audio never leaves it.
- **Multimodal LLM API.** Speech segments are sent to an API your company provides.

Translation can also use either an OpenAI-compatible API or a model on this PC. Meeting minutes go through an OpenAI-compatible API.

> KikuCaption is written in Rust (Tauri 2 + Svelte) and the source is in `rust/`. The executable is about 19 MB and the release zip is about 21 MB.
> Settings, API keys, dictionaries, the meeting database and meeting files from earlier versions keep working. Developer notes are in [`docs/Rust.md`](docs/Rust.md) (Chinese).

## Features

- **Recording:**
  - Records the whole screen or a single window to MP4.
  - Captures system audio and the microphone together, so your own voice can go into the recording and the captions.
- **Recognition:**
  - In local mode, recognition runs on this PC and audio never leaves it.
  - 17 languages, including Chinese, English, Japanese, Korean, Cantonese, French, German, Spanish and Russian. Multilingual SenseVoice and Whisper models cover the languages below and the rest.
  - Models are downloaded, updated, selected and removed in the model market. The app never switches between local models and the cloud on its own.

    | Language | Standard (default) | Low-latency (streaming) | Lightweight (TinyASR) |
    |---|---|---|---|
    | Japanese | Parakeet CTC | Nemotron | `tinyasr-ja` (`ja.tzf`) |
    | English | Parakeet v3 | Nemotron | `tinyasr-en-ru-uk` (`en-ru-uk.tzf`) |
    | Chinese | X-ASR | X-ASR streaming | `tinyasr-zh` (`zh.tzf`) |
  - In API mode, speech is split into segments on this PC and each segment is sent to the configured multimodal model.
- **Viewing captions:**
  - Progressive captions.
  - An always-on-top caption overlay.
  - A full meeting timeline from the first line to the last.
- **Saving and export:**
  - Final captions are saved to SQLite as they arrive and can be exported as JSON, TXT and SRT.
  - Meetings recover after a crash.
- **Translation:** Optional, into the current UI language, through your company's OpenAI-compatible API or a model on this PC: M2M100 (about 636 MB, more languages) or Firefox translation (about 324 MB, fast and light, into Chinese, English or Japanese). Japanese–Chinese is weaker than the cloud API. Lines already in that language are not translated.
- **Dictionaries:** Terminology dictionaries store an Initial Prompt and Hotwords per recognition language, and you can switch between them.
- **Speaker labels:**
  - Captions can carry speaker labels (S1, S2, …).
  - Voiceprints are computed in memory only; they are never saved or uploaded.
- **Meeting minutes:**
  - Generated as Markdown from the final original captions.
  - Local mode sends no audio or video; API mode sends only the speech segments.
- **Playback:**
  - Built-in meeting playback; click a caption to jump to that moment.
  - Adjustable caption time offset.
- **Search and history:**
  - Search captions and browse past meetings.
  - Delete a whole meeting.
- **System tray:** Minimizes to the tray. From the tray you can start or stop a meeting, show the overlay, toggle click-through or open the main window.
- **Push to talk:** Hold a hotkey to have your words translated and spoken, with a cloud voice, a Windows system voice or Supertonic 3 on this PC (Japanese and English). See [`docs/PushToTalk.md`](docs/PushToTalk.md) (Chinese).
- **Recording alerts:** A warning as soon as the screen recording stops or has no picture. Captions are not affected.
- **UI languages:** 15: Chinese, English, Japanese, Korean, Spanish, French, German, Portuguese, Italian, Russian, Hindi, Indonesian, Vietnamese, Thai and Turkish.

## Requirements

- Windows 11 x64, 16 GB of RAM recommended.
- Uses the Microsoft Edge WebView2 Runtime that ships with Windows 11; nothing else to install.
- No Python needed. The sherpa-onnx runtime is in `tools\sherpa-onnx` (`sherpa-onnx-c-api.dll` and `onnxruntime.dll`, about 22 MB).
- No GPU needed; recognition runs on the CPU.
- **Local model:** the standard (offline), low-latency (streaming) or lightweight (TinyASR) model for the chosen language. TinyASR is about 35–45 MB; the others are about 170–680 MB. The default Japanese model, Parakeet CTC, is about 625 MB.
  - Download and select models in the model market.
  - Models marked "Recommended" suit this PC. The app never switches models on its own.
- **API mode** also needs Silero VAD (about 0.6 MB).
- **Speaker labels** need 3D-Speaker CAM++ (about 27 MB).
- Silero VAD and CAM++ are in the "Other" section of the model market.

The local model loads when recognition starts and uses extra memory while loaded. It is released when the meeting ends. There is no separate background warm-up switch.

## Installing a release

1. Download `KikuCaption-<version>-full-rust-x86_64-pc-windows-gnu.zip` from [Releases](../../releases).
2. Unzip it into a folder your user can write to, such as the Desktop or Documents. `WebView2Loader.dll` must stay next to `KikuCaption.exe`.
3. Start `KikuCaption.exe` and wait for the automatic environment check to finish.
4. Open the model market and download the models you need. Every download is checked against its SHA-256.
   - The local model for your recognition language. Local captions need it.
   - Silero VAD, if you use API mode.
   - The voiceprint model, if you want speaker labels.

The release bundles FFmpeg in `tools\ffmpeg`. If you build the package yourself, set the FFmpeg path in Settings.

## Model folder

The default model folder is:

```text
models\sherpa\
├─ parakeet-tdt_ctc-0.6b-ja-int8\model.int8.onnx                 (Japanese offline, default)
├─ parakeet-tdt_ctc-0.6b-ja-int8\tokens.txt
├─ nemotron-3.5-asr-streaming-0.6b-560ms-int8\encoder.int8.onnx  (Japanese streaming)
├─ nemotron-3.5-asr-streaming-0.6b-560ms-int8\decoder.int8.onnx
├─ nemotron-3.5-asr-streaming-0.6b-560ms-int8\joiner.int8.onnx
├─ nemotron-3.5-asr-streaming-0.6b-560ms-int8\tokens.txt
├─ silero_vad.onnx
└─ speaker\3dspeaker_speech_campplus_sv_zh-cn_16k-common.onnx
```

Each local model needs these files:

| Model | Files |
|---|---|
| Offline Parakeet | `model.int8.onnx`, `tokens.txt` |
| Streaming Nemotron | `encoder.int8.onnx`, `decoder.int8.onnx`, `joiner.int8.onnx`, `tokens.txt` |
| TinyASR | one `.tzf` file (`ja.tzf`, `en-ru-uk.tzf`, `zh.tzf`); downloaded as `.tzf.gz`, SHA-256 verified, decompressed locally |

| Language | Offline folder | Streaming folder |
|---|---|---|
| English | `parakeet-tdt-0.6b-v3-int8\` | `nemotron-speech-streaming-en-0.6b-560ms-int8\` |
| Chinese | `x-asr-zh-en-punct-int8\` | `x-asr-160ms-streaming-zh-en-punct-int8\` |

TinyASR folders are `tinyasr-ja\`, `tinyasr-en-ru-uk\`, `tinyasr-zh\`, each with a single `.tzf` file.

- **Model updates:** When a new version changes a model's files, the model market shows "Update available" on that installed model. "Update" downloads the new files and replaces the old ones only after every file passes its check.
- **Other models:** API mode needs `silero_vad.onnx`. Speaker labels need the CAM++ model; without it captions still work, just without S1, S2.
- **No download access:**
  - Point `ModelDownload:BaseUrl` in `appsettings.json` at an internal mirror. Files must still match the fixed SHA-256 values.
  - Or place the files listed in [`docs/UserGuide.md`](docs/UserGuide.md) into the folders above by hand.
- **Runtime libraries** are not in this folder; they are in `tools\sherpa-onnx`.

## First run

1. Open the environment status at the top right and check that these are OK:
   - the sherpa-onnx runtime;
   - the models the current caption mode needs (local mode: the model for the chosen language; API mode: Silero VAD and the speech recognition API);
   - the audio output device;
   - FFmpeg;
   - the output folder and free disk space.
2. Settings → General:
   - choose the UI language, default recognition language, caption mode and meeting output folder;
   - leave "Show speakers" on if you want speaker labels.
3. Under Settings → Captions, adjust the overlay font size, font, opacity and number of lines.
4. To recognize domain terms better:
   - copy the built-in dictionary under Dictionary;
   - add your terms;
   - make it the current dictionary.
5. For cloud translation or meeting minutes, go to Settings → API settings.
   - Add a provider: address, authentication mode and API key.
   - Choose the models for translation and minutes, then test them.
   - To translate on this PC only, set the translation engine there to "Local model".
6. For API caption mode, choose the provider and model for speech recognition on the same page, then test.

## Recording a meeting

1. Choose the recognition language on the home page.
2. Turn translation on if needed. The source language follows the recognition language; the target language is the UI language.
3. Click "Start meeting".
4. Choose the whole screen or a window, and whether to capture system audio and the microphone.
5. While the meeting runs:
   - the full caption list is on the right;
   - the caption overlay can be shown on its own, kept on top or made click-through.
6. Click "Stop". The recording finishes safely, captions are written and files are exported.

You can minimize to the notification area during a meeting. Recognition, recording, translation and caption saving keep running.

## History, search and playback

- Past meetings are listed on the left of the home page; select one to load all its captions.
- "Playback" opens the MP4 in the playback window. Click a caption to jump there, and change the playback speed.
- "Search" finds text in originals or translations and jumps to the caption and playback position.
- If captions are consistently out of sync with the video, adjust the caption time offset in the playback window.
- Deleting a meeting asks for confirmation. It then removes the database records and the meeting's whole output folder, and cannot be undone.

## Translation and meeting minutes

Cloud translation sends only finalized original captions. It never sends audio, video or partial captions. Local translation stays on this PC.

- The target language is the UI language; a line already in that language is not translated.
- Unticking translation on the home page stops new translation jobs for the following captions.

After a meeting stops, or when you open a past meeting, you can generate meeting minutes:

- **Lecture:** summary, main topics, key points, procedures, conclusions and cautions.
- **Discussion:** overview, topics, main views, decisions, action items, open questions and risks.
- **Speaker labels:**
  - When captions carry S1, S2 labels, the minutes can tell speakers apart.
  - Labels come from on-device voiceprint clustering, not real names. Roles such as host are not inferred.
- **Input:** only the final original captions. No translations, audio or video.
- **Output:** saved in the meeting folder as `minutes.json` (state) and `meeting-minutes.md` (for reading).

API keys are encrypted per user with Windows DPAPI. They are never written to `appsettings.json`, SQLite, meeting files or logs.

## Meeting output

Each meeting gets its own folder, usually containing:

```text
Meetings\<date-time_session-id>\
├─ meeting.mp4
├─ transcript.json
├─ transcript.txt
├─ transcript.srt
├─ translation.srt
├─ minutes.json / meeting-minutes.md          # after minutes are generated
└─ session.json
```

- The database is `kikucaption.db` in the output root by default.
- Meeting files are user data and are not deleted when the app is uninstalled.

## Troubleshooting

### The app does not start

- Check that `KikuCaption.exe` and `WebView2Loader.dll` are in the same folder.
- If it will not start again after a crash:
  - in Task Manager, end the leftover `msedgewebview2.exe` processes whose command line contains `com.kikucaption.app`;
  - try again.
- A few stripped-down systems need the Microsoft Edge WebView2 Runtime installed.

### The environment check says the sherpa-onnx runtime is missing

`tools\sherpa-onnx` must contain `sherpa-onnx-c-api.dll` and `onnxruntime.dll`. Unzip the full release again, or run `scripts/fetch-sherpa-onnx.sh` in a source checkout.

### Recognition is slow to start

Local mode loads the recognition model first, which takes a few seconds. After that, recognition runs much faster than real time.

### Translation or minutes fail

1. Run "Test connection" in the translation settings.
2. Check the Endpoint, Model/Deployment, API Version, authentication mode and API key.

An HTTP 200 that still fails usually means the company API returned content that is not the expected JSON.

### Recording fails but captions work

Check FFmpeg and the recording target. Recording failures are isolated from captions, which keep being saved.

## Privacy

- **Local caption mode and dictionaries** run on this PC.
  - The network is used only when you click "Download" for a model.
  - Voiceprints are computed in memory.
- **API caption mode** sends speech segments to the speech recognition API.
- **Cloud translation and minutes** send only final text, never audio. Local translation does not use the network.
- **Logs** never record full captions, translated text, raw PCM or API keys.
- Follow your company's policies on recording, transcribing and handling meeting data.

## Building from source

Requirements:

- Windows 11 and Node.js.
- MSYS2 UCRT64 with these packages: `mingw-w64-ucrt-x86_64-rust`, `gcc`, `cmake`, `ninja`, `clang`.

Cargo runs through `scripts/cargo-ucrt.sh`, from Git Bash or PowerShell:

```bash
cd rust/ui && npm install && npm run build && cd ../..
scripts/fetch-sherpa-onnx.sh                            # tools/sherpa-onnx (not compiled)
scripts/cargo-ucrt.sh build --release -p kiku-app       # KikuCaption.exe
scripts/cargo-ucrt.sh build --release -p kiku-cli       # kiku-cli.exe
scripts/cargo-ucrt.sh test --workspace
```

The minimal FFmpeg is built separately, in an MSYS2 UCRT64 terminal:

```bash
./scripts/build-ffmpeg-min.sh    # output in tools/ffmpeg
```

To build the release package (a release folder, a zip and its SHA-256):

```powershell
.\scripts\publish-rust.ps1
```

- **What the package contains:** the release folder and zip include `tools\sherpa-onnx` and `tools\ffmpeg`. They never include models, meeting data, logs or keys.
- **More detail:** tests, folder layout and `kiku-cli` usage are in [`docs/Rust.md`](docs/Rust.md) (Chinese).

## Documentation

The documents below are in Chinese.

- [`docs/UserGuide.md`](docs/UserGuide.md): detailed user guide
- [`docs/Rust.md`](docs/Rust.md): architecture (Tauri 2 + Svelte), build, tests and release
- [`docs/Delivery.md`](docs/Delivery.md): release and delivery notes
- Module notes:
  - [`docs/Storage.md`](docs/Storage.md)
  - [`docs/Recording.md`](docs/Recording.md)
  - [`docs/Translation.md`](docs/Translation.md)
  - [`docs/Recovery.md`](docs/Recovery.md)
  - [`docs/FFmpeg.md`](docs/FFmpeg.md)
  - [`docs/Security.md`](docs/Security.md)
- [`docs/Verification.md`](docs/Verification.md): test and manual verification records
- [`PROJECT.md`](PROJECT.md): the original requirements and milestone baseline from the start of the project, not the current feature list

## License and third-party components

- **Third-party notices:** third-party dependencies and redistribution obligations are listed in [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md).
- **FFmpeg:** the bundled FFmpeg is a GPL build. Follow its license when you redistribute it.

KikuCaption — Designed & built by Yu. Contributor: Claude.
