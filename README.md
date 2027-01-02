# Rebind

A small tool that fixes messy EPUB files so they actually read properly on your e-reader.

Ever load an e-book and run into any of these?

- The book says **1,200+ pages** when it's really ~500, because every footnote got split into its own separate page.
- You finish the very last chapter, and your e-reader still says **40% or 75%** instead of **Finished**, because of a huge paperback index or hundreds of endnote pages sitting at the back.
- Tapping a footnote does nothing, jumps you to the back of the book instead of popping up, or is so tiny and un-underlined that tapping it just turns the page.

Rebind scans an EPUB, tells you in plain English what's bloating or breaking it, lets you choose what to fix, and saves a clean copy. **Your original file is never modified.**

It works for **any e-reader or reading app** (Kindle, Kobo, PocketBook, Boox, KOReader, Apple Books, Foliate, Calibre, and more). If you read on a **Kobo**, it also has optional `.kepub.epub` export and a Wi-Fi download page built in.

---

## Easiest Way to Use It: The Local Web UI

If you normally plug your e-reader in with a USB cable (or just prefer clicking over typing commands), use the built-in web interface. Nothing gets uploaded to the internet; it runs completely offline on your own computer.

1. Run:
   ```sh
   rebind serve
   ```
2. Open **http://127.0.0.1:8080** in your browser.
3. **Drag and drop** an `.epub` file onto the page.
4. **Look over what Rebind found.** You'll see the real page breakdown, where the last chapter actually ends, and simple dropdowns for what to do:
   - **Footnotes:** Put them into a single hidden pop-up notes file (`linear="no"`, *recommended*, zero footnote pages cluttering chapters), put them at the bottom of each chapter, remove them (plain verse/line numbers are never touched), or leave them alone.
   - **Footnote links:** Add `[a]` brackets or underlines to clickable footnote markers so they're easy to tap on an e-ink screen.
   - **Backmatter & Index:** For each extra section sitting after the final chapter (paperback Index, Bibliography, "Also By" ads, previews), pick **Remove**, **Move to Front** (keeps the content while letting the final chapter be the true last page so your reader marks the book *Finished*), or **Keep**.
   - **Output format:**
     - **Standard EPUB (`.epub`)** works on almost every e-reader and reading app (Kindle via Send to Kindle/Calibre, KOReader, PocketBook, Boox, Apple Books, etc.).
     - **Kobo KePub (`.kepub.epub`)** is best if you use stock **Kobo** software, since Kobo only turns on pop-up footnotes and native chapter stats for `.kepub.epub` files.
   - **Kobo KePub font size:** Kobo's KePub engine natively renders text about 1.5× smaller than regular `.epub` files at the same slider setting. Pick **Match regular EPUB size (1.5×)** if you mix regular `.epub`s and `.kepub.epub`s so you don't have to keep sliding the font size back and forth.
5. Click **Rebind & Verify Book**. Rebind applies your choices, checks that every chapter and internal link is intact, shows the before/after stats, and gives you a download button to copy the clean file straight onto your e-reader.

> **Kobo Wi-Fi tip:** If you run `rebind serve --host 0.0.0.0 --port 8080` on your laptop or Raspberry Pi, you can open `http://<your-ip>:8080/kobo` in your Kobo's built-in browser and tap to download any book you just fixed straight over Wi-Fi.

---

## Other Ways to Use Rebind

### Command Line (Single Books or Folders)
Handy for cleaning a whole folder at once or plugging into your own scripts:

```sh
# Inspect a book without changing anything
rebind analyze book.epub

# Fix as a standard EPUB (works on any e-reader)
rebind fix book.epub

# Fix for Kobo (native pop-up footnotes + stats)
rebind fix book.epub --target kepub

# Fix for Kobo and scale text 1.5x to match regular EPUB font slider size
rebind fix book.epub --target kepub --kepub-font-scale match-epub

# Keep the index/backmatter, just move it to the front so the last chapter hits 100%
rebind fix book.epub --move-backmatter-front

# Clean an entire folder of EPUBs
rebind batch ./messy_books --out-dir ./clean_books
```

### Watch Folder (Great for a Raspberry Pi / Home Server)
Drop any messy EPUB into an `inbox` folder and Rebind waits until the file finishes copying, cleans and verifies it, and writes the fixed book into `clean`:

```sh
rebind watch --inbox /srv/books/inbox --outbox /srv/books/clean --target epub3
```
*(Use `--target kepub` if you want `.kepub.epub` output for Kobo.)* If a file is corrupted, Rebind writes an error report to `_quarantine` instead of getting stuck in a loop.

### Inside KOReader (Right on Your E-Reader — Works for Both KOReader & Stock Kobo)
If you have **KOReader** installed (on Kobo, Kindle, PocketBook, or Android), you can fix books right from the in-book menu — whether you read inside KOReader **or** switch back to stock Kobo:

1. Copy `koreader/rebind.koplugin` into your device's `koreader/plugins/` folder.
2. Pick a backend:
   - **Fully offline (Kobo, Kindle, PocketBook):** put the ARMv7 `rebind` binary at `koreader/plugins/rebind.koplugin/bin/rebind` (`chmod +x`).
   - **Over Wi-Fi / Tailscale (works on Android KOReader too):** open **Tools → Rebind EPUB Repair → Configure Pi / Remote Server URL** and point it at your `rebind serve` server (e.g. `http://raspberrypi.local:8080` or your Tailscale Funnel HTTPS URL).
3. Open a messy EPUB → **Tools → Rebind EPUB Repair → Inspect & Fix Current EPUB** → pick your mode:
   - **For KOReader (EPUB 3):** repairs the book in place and reloads immediately.
   - **For Stock Kobo (KePub):** lets you pick your font scale (`1.0×`, `1.5×`, `1.7×`, `1.3×`), saves `<book>.rebind.kepub.epub`, and moves the original into a hidden `.rebind-backups/` folder so stock Kobo doesn't show duplicates.
4. *(Stock Kobo tip)* Drop `koreader/nickelmenu/rebind` into `.adds/nm/rebind` on your Kobo to get a 1-tap **Rescan Books (Rebind)** button in NickelMenu — no reboot or USB cable needed to import newly rebound KePubs into stock Kobo.

Rebind always archives the original into `.rebind-backups/` before replacing or exporting, and rolls back automatically if anything fails.

---

## Building From Source

Requires [Rust](https://rustup.rs/) (stable):

```sh
git clone https://github.com/drinduka383/rebind.git
cd rebind
cargo build --release -p rebind-cli
```

This builds a single standalone executable at `target/release/rebind` (`rebind.exe` on Windows) with no external runtimes or dependencies.

---

## For Developers

Rebind is a pure-Rust Cargo workspace (zero C/OpenSSL dependencies, `#![forbid(unsafe_code)]`, strict `clippy::pedantic`, no `unwrap`/`expect`/`panic` in production code):

- `crates/rebind-core`: pure, zero-I/O EPUB parser, link-graph indexer, diagnosers, DOM transforms, verification gate, and EPUB 3 emitter. Uses a compile-time typestate pipeline (`RawArchive` → `Parsed` → `Indexed` → `Diagnosed` → `Planned` → `Transformed` → `Verified` → `EmittedArchive`) so unverified books cannot be emitted.
- `crates/rebind-kepub`: pure DOM-aware `.kepub.epub` emitter (`#book-columns`/`#book-inner` + `koboSpan` sentence wrapping that preserves `noteref`/`aside` pop-up markup).
- `crates/rebind-web`: Axum API, embedded single-file SPA, and zero-JS `/kobo` shelf, driven by an explicit `SessionState` FSM and matching frontend reducer.
- `crates/rebind-cli`: CLI wrapper and watch-folder daemon driven by an explicit `FileJobState` FSM.
- `koreader/rebind.koplugin`: thin Lua plugin driven by an explicit Lua FSM (`fsm.lua`, testable standalone with `lua5.4 koreader/rebind.koplugin/test_fsm.lua`).

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# Optional test against any real local EPUB
REBIND_REAL_EPUB_FIXTURE=/path/to/book.epub cargo test -p rebind-kepub

# Static musl builds for Raspberry Pi (64-bit) & Linux e-readers (ARMv7)
./scripts/cross-build.sh
```

## License

MIT. See [LICENSE](LICENSE).
