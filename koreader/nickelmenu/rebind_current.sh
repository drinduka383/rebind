#!/bin/sh
# 1-tap Stock Kobo (NickelMenu) script: rebinds the most recently opened EPUB
# into a verified 1.7x Kobo KePub using the local offline ARMv7 `rebind` binary,
# archives the original into hidden `.rebind-backups/`, and lets NickelMenu
# chain `rescan_books_full` so the fixed book appears immediately.

CONF="/mnt/onboard/.kobo/Kobo/Kobo eReader.conf"
REBIND_BIN="/mnt/onboard/.adds/koreader/plugins/rebind.koplugin/bin/rebind"
FONT_SCALE="${REBIND_FONT_SCALE:-1.7}"

if [ ! -f "$REBIND_BIN" ]; then
    echo "Rebind binary not found at:"
    echo "$REBIND_BIN"
    exit 1
fi

if [ ! -f "$CONF" ]; then
    echo "Kobo config not found."
    exit 1
fi

RAW_ID=$(grep '^MostRecentReadID=' "$CONF" | head -n 1 | sed 's/^MostRecentReadID=//; s/\r$//')
BOOK=$(printf '%s' "$RAW_ID" | sed 's|^file://||')

if [ -z "$BOOK" ] || [ ! -f "$BOOK" ]; then
    # Fallback: decode basic %20 spaces if Kobo stored a URL-encoded path.
    DECODED=$(printf '%s' "$BOOK" | sed 's/%20/ /g')
    if [ -n "$DECODED" ] && [ -f "$DECODED" ]; then
        BOOK="$DECODED"
    else
        echo "No recently opened EPUB found."
        echo ""
        echo "Open a sideloaded .epub first, then"
        echo "tap Rebind This Book."
        exit 1
    fi
fi

BASE=$(basename "$BOOK")
DIR=$(dirname "$BOOK")
LOWER=$(printf '%s' "$BASE" | tr 'ABCDEFGHIJKLMNOPQRSTUVWXYZ' 'abcdefghijklmnopqrstuvwxyz')

case "$LOWER" in
    *.rebind.kepub.epub)
        echo "Already rebound:"
        echo "$BASE"
        exit 1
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
        exit 1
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

if [ "$RC" -ne 0 ] || [ ! -s "$TMP_OUT" ]; then
    rm -f "$TMP_OUT"
    echo "Rebind failed (exit $RC):"
    echo "$SUMMARY"
    exit 1
fi

if ! mv "$TMP_OUT" "$OUT_PATH" 2>/dev/null; then
    if ! cp "$TMP_OUT" "$OUT_PATH" 2>/dev/null; then
        rm -f "$TMP_OUT"
        echo "Failed saving output to:"
        echo "$OUT_PATH"
        exit 1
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
    echo "you want to delete the old .epub)."
fi
echo "Rescanning Kobo library..."
exit 0
