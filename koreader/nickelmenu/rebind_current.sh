#!/bin/sh
# 1-tap Stock Kobo (NickelMenu) script: rebinds the most recently opened EPUB
# into a verified 1.7x Kobo KePub using the local offline ARMv7 `rebind` binary,
# archives the original into hidden `.rebind-backups/`, and sets a flag so
# NickelMenu only chains `rescan_books_full` when a book was actually converted.
#
# NOTE: NickelMenu hides stdout if a `cmd_output` script exits non-zero, so this
# script always exits 0 after printing a human-readable message and signals
# rescan eligibility via `/tmp/rebind-rescan`.

CONF="/mnt/onboard/.kobo/Kobo/Kobo eReader.conf"
REBIND_SRC="/mnt/onboard/.adds/koreader/plugins/rebind.koplugin/bin/rebind"
REBIND_BIN="$REBIND_SRC"
FONT_SCALE="${REBIND_FONT_SCALE:-1.7}"
RESCAN_FLAG="/tmp/rebind-rescan"

rm -f "$RESCAN_FLAG"

if [ ! -f "$REBIND_SRC" ]; then
    echo "Rebind binary not found at:"
    echo "$REBIND_SRC"
    exit 0
fi

# Ensure executable even if FAT32 mount lacks +x bits.
if [ ! -x "$REBIND_BIN" ]; then
    cp "$REBIND_SRC" /tmp/rebind 2>/dev/null && chmod +x /tmp/rebind 2>/dev/null
    REBIND_BIN="/tmp/rebind"
fi

if [ ! -f "$CONF" ]; then
    echo "Kobo config not found."
    exit 0
fi

RAW_ID=$(grep '^MostRecentReadID=' "$CONF" | head -n 1 | sed 's/^MostRecentReadID=//; s/\r$//')
BOOK=$(printf '%s' "$RAW_ID" | sed 's|^file://||')

if [ -z "$BOOK" ] || [ ! -f "$BOOK" ]; then
    DECODED=$(printf '%s' "$BOOK" | sed 's/%20/ /g')
    if [ -n "$DECODED" ] && [ -f "$DECODED" ]; then
        BOOK="$DECODED"
    else
        echo "No recently opened sideloaded EPUB found."
        echo ""
        echo "Open an .epub book first, then tap"
        echo "Rebind This Book."
        exit 0
    fi
fi

BASE=$(basename "$BOOK")
DIR=$(dirname "$BOOK")
LOWER=$(printf '%s' "$BASE" | tr 'ABCDEFGHIJKLMNOPQRSTUVWXYZ' 'abcdefghijklmnopqrstuvwxyz')

case "$LOWER" in
    *.rebind.kepub.epub)
        echo "Already rebound!"
        echo "$BASE"
        exit 0
        ;;
    *.kepub.epub)
        STEM=$(printf '%s' "$BASE" | sed 's/\.[Kk][Ee][Pp][Uu][Bb]\.[Ee][Pp][Uu][Bb]$//')
        ;;
    *.epub)
        STEM=$(printf '%s' "$BASE" | sed 's/\.[Ee][Pp][Uu][Bb]$//')
        ;;
    *)
        echo "Not an EPUB file:"
        echo "$BASE"
        echo ""
        echo "Rebind only repairs .epub files."
        exit 0
        ;;
esac

OUT_NAME="${STEM}.rebind.kepub.epub"
OUT_PATH="${DIR}/${OUT_NAME}"
BACKUP_DIR="${DIR}/.rebind-backups"
BACKUP_PATH="${BACKUP_DIR}/${BASE}"
TMP_OUT="/tmp/rebind-current.kepub.epub"

rm -f "$TMP_OUT"
SUMMARY=$("$REBIND_BIN" fix "$BOOK" --target kepub --kepub-font-scale "$FONT_SCALE" -o "$TMP_OUT" 2>&1)
RC=$?

# Fallback: if running directly from FAT32 failed with 126 (permission/noexec), copy to /tmp and retry.
if [ "$RC" -eq 126 ] && [ "$REBIND_BIN" != "/tmp/rebind" ]; then
    cp "$REBIND_SRC" /tmp/rebind 2>/dev/null && chmod +x /tmp/rebind 2>/dev/null
    REBIND_BIN="/tmp/rebind"
    SUMMARY=$("$REBIND_BIN" fix "$BOOK" --target kepub --kepub-font-scale "$FONT_SCALE" -o "$TMP_OUT" 2>&1)
    RC=$?
fi

if [ "$RC" -ne 0 ] || [ ! -s "$TMP_OUT" ]; then
    rm -f "$TMP_OUT"
    echo "Rebind error (exit $RC):"
    echo "$SUMMARY"
    exit 0
fi

if ! mv "$TMP_OUT" "$OUT_PATH" 2>/dev/null; then
    if ! cp "$TMP_OUT" "$OUT_PATH" 2>/dev/null; then
        rm -f "$TMP_OUT"
        echo "Failed saving output to:"
        echo "$OUT_PATH"
        exit 0
    fi
    rm -f "$TMP_OUT"
fi

mkdir -p "$BACKUP_DIR" 2>/dev/null
ARCHIVED=0
if [ ! -f "$BACKUP_PATH" ]; then
    if mv "$BOOK" "$BACKUP_PATH" 2>/dev/null; then
        ARCHIVED=1
    fi
else
    if rm -f "$BOOK" 2>/dev/null; then
        ARCHIVED=1
    fi
fi

touch "$RESCAN_FLAG"

STATS=$(printf '%s\n' "$SUMMARY" | grep -E 'Spine files|Est\. pages|Body ends at|Footnotes' | sed 's/^  //')
echo "Rebound cleanly!"
echo "$OUT_NAME"
echo ""
if [ -n "$STATS" ]; then
    echo "$STATS"
    echo ""
fi
if [ "$ARCHIVED" -eq 1 ]; then
    echo "Original archived in .rebind-backups/."
else
    echo "Saved alongside original (close book if"
    echo "you want to remove the old .epub)."
fi
echo "Rescanning Kobo library..."
exit 0
