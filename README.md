# Rebind

**Universal EPUB structural repair tool in Rust** — diagnoses and repairs e-reader breaking defects across **any e-reader**, with a first-class **Kobo `.kepub.epub`** output target, **CLI + Raspberry Pi watch daemon**, **embedded local Web UI** (plus a zero-JS `/kobo` wireless e-ink shelf), and a thin **KOReader `.koplugin`**.

## What Rebind Fixes

- **Exploded footnote files** (e.g. legacy Calibre conversions that split hundreds of footnotes into 1-sentence `.xhtml` files, adding hundreds of blank/bloat pages after the last chapter).
- **Broken or non-popup footnotes** — repairs empty `<a id="..."></a>` targets, synthesizes missing return backlinks, upgrades to **EPUB 3 semantic pop-ups** (`epub:type="noteref"` + `<aside epub:type="footnote">`), and optionally polishes tiny un-underlined triggers (`[a]`) while leaving plain verse/line numbers untouched.
- **Progress-ruining print indexes & trailing backmatter** — detects print-page Indexes and non-body backmatter sitting after the final chapter, letting you **Remove**, **Move to Front**, or **Keep** each section so the final content page is literally **100% Finished**.
- **Container & layout hygiene** — upgrades EPUB 2 packages to EPUB 3.0 with `nav.xhtml` (retaining `toc.ncx` fallback), prunes dead stylesheet links & empty Calibre spacer divs, normalizes oversized fixed-pixel CSS dimensions, and guarantees 0 broken internal links via a mandatory pre-emit verification gate.

## Architecture (Zero Implicit State Machines)

All crates enforce `#![forbid(unsafe_code)]`, `clippy::pedantic`, and deny `unwrap_used`, `expect_used`, `panic`, `todo`, and `unimplemented`:

| Crate / Component | Role |
| :--- | :--- |
| `crates/rebind-core` | Pure, zero-I/O **compile-time typestate pipeline**: `Book<RawArchive> -> Book<Parsed> -> Book<Indexed> -> Book<Diagnosed> -> Book<Planned> -> Book<Transformed> -> Book<Verified> -> EmittedArchive`. Illegal stage orderings fail at compile time, and unverified books cannot be emitted. |
| `crates/rebind-kepub` | Pure DOM-aware Kobo `.kepub.epub` emitter (`#book-columns > #book-inner` + `koboSpan` sentence wrapping that preserves `noteref`/`aside` pop-up semantics). |
| `crates/rebind-web` | Axum API + explicit `SessionState` FSM + embedded drag-and-drop SPA (explicit JS reducer) + zero-JS `/kobo` wireless download shelf for Kobo's built-in e-ink browser. |
| `crates/rebind-cli` | Single static binary: `analyze`, `fix`, `batch`, `watch` (explicit `FileJobState` FSM with partial-upload stabilization, atomic commits & quarantine reports), and `serve`. |
| `koreader/rebind.koplugin` | Thin KOReader Lua plugin backed by an explicit Lua FSM (`fsm.lua`), supporting offline static ARM binaries (Kobo/Kindle/PocketBook) or a LAN Pi server (Android/Wi-Fi), with mandatory `.orig.epub` backup and automatic rollback. |

---

## Daily Workflows

### 1. Desktop + USB Cable (Local Web UI)
```sh
rebind serve --host 127.0.0.1 --port 8080
```
Open `http://127.0.0.1:8080`, drop an EPUB, review the diagnosis and per-section toggles, click **Rebind & Verify Book**, and save the `.epub` or `.kepub.epub` directly onto your plugged-in Kobo, Kindle, PocketBook, or Android e-reader.

### 2. CLI (Single File or Folder Batch)
```sh
# Diagnose without modifying anything
rebind analyze book.epub

# Universal EPUB 3 (KOReader, Apple Books, Kindle Send-to-Kindle, PocketBook)
rebind fix book.epub

# Kobo native .kepub.epub (unlocks pop-up footnotes & native Kobo stats)
rebind fix book.epub --target kepub

# Keep backmatter by moving Index/Bibliography ahead of main text (final chapter = 100%)
rebind fix book.epub --target kepub --move-backmatter-front

# Batch a whole folder
rebind batch ./messy_books --out-dir ./clean_books --target kepub
```

### 3. Raspberry Pi / Homelab (Watch Folder + Wireless Kobo Shelf)
```sh
# Auto-clean any EPUB dropped into ./inbox (waits until upload finishes, writes atomically)
rebind watch --inbox /srv/books/inbox --outbox /srv/books/clean --target kepub

# Or host the Web UI + zero-JS Kobo browser download page on LAN:
rebind serve --host 0.0.0.0 --port 8080 --default-target kepub
```
On your Kobo, open the built-in browser to `http://<raspberry-pi>:8080/kobo` to download any rebound `.kepub.epub` wirelessly over Wi-Fi.

### 4. On-Device inside KOReader (`koreader/rebind.koplugin`)
1. Copy `koreader/rebind.koplugin` into `<koreader>/plugins/rebind.koplugin`.
2. Choose either backend:
   - **Offline mode (Kobo / Kindle / PocketBook):** place the ARMv7 static binary at `koreader/plugins/rebind.koplugin/bin/rebind` (`chmod +x`).
   - **Pi / Server mode (also works on Android KOReader):** open **Tools → Rebind EPUB Repair → Configure Pi / Remote Server URL** and set `http://<pi-ip>:8080`.
3. Open any EPUB → **Tools → Rebind EPUB Repair → Inspect & Fix Current EPUB** → adjust options → tap **Rebind & Reload**. The original file is always backed up to `.orig.epub` first.

---

## Building & Cross-Compiling

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --release -p rebind-cli
```

To also run the optional real-EPUB round-trip test against a local file:
```sh
REBIND_REAL_EPUB_FIXTURE=/path/to/book.epub cargo test -p rebind-kepub
```

### Cross-Compiling Static Binaries for Raspberry Pi & Linux E-Readers
All dependencies are pure Rust (zero C/OpenSSL dependencies):
```sh
# Raspberry Pi (64-bit)
rustup target add aarch64-unknown-linux-musl
cargo zigbuild --release -p rebind-cli --target aarch64-unknown-linux-musl

# Raspberry Pi (32-bit), Kobo, modern Kindle, PocketBook
rustup target add armv7-unknown-linux-musleabihf
cargo zigbuild --release -p rebind-cli --target armv7-unknown-linux-musleabihf
```

## License

MIT — see [LICENSE](LICENSE).
