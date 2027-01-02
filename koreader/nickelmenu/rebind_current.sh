#!/bin/sh
# 1-tap Stock Kobo (NickelMenu) script: rebinds the most recently opened EPUB
# into a verified 1.7x Kobo KePub using the local offline ARMv7 `rebind` binary,
# archives the original into hidden `.rebind-backups/`, and displays a clear
# before/after popup dialog (never wiped out by an immediate auto-exit).

CONF="/mnt/onboard/.kobo/Kobo/Kobo eReader.conf"
REBIND_SRC="/mnt/onboard/.adds/koreader/plugins/rebind.koplugin/bin/rebind"
REBIND_BIN="$REBIND_SRC"
FONT_SCALE="${REBIND_FONT_SCALE:-1.7}"

if [ ! -f "$REBIND_SRC" ]; then
    echo "Rebind binary not found at:"
    echo "$REBIND_SRC"
    exit 0
fi

# Cache executable copy in /tmp once per boot if FAT32 mount lacks +x.
if [ ! -x "$REBIND_BIN" ]; then
    if [ ! -x /tmp/rebind ]; then
        cp "$REBIND_SRC" /tmp/rebind 2>/dev/null && chmod +x /tmp/rebind 2>/dev/null
    fi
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
        echo "Open a plain .epub, exit back to Home"
        echo "once so Kobo saves it, then tap"
        echo "Rebind Last Book."
        exit 0
    fi
fi

BASE=$(basename "$BOOK")
DIR=$(dirname "$BOOK")
LOWER=$(printf '%s' "$BASE" | tr 'ABCDEFGHIJKLMNOPQRSTUVWXYZ' 'abcdefghijklmnopqrstuvwxyz')

case "$LOWER" in
    *.rebind.kepub.epub)
        echo "Last saved book is already rebound:"
        echo "$BASE"
        echo ""
        echo "Tip: if you just opened a new .epub,"
        echo "exit back to Home once so Kobo saves"
        echo "it, then tap Rebind Last Book."
        exit 0
        ;;
    *.kepub.epub)
        STEM=$(printf '%s' "$BASE" | sed 's/\.[Kk][Ee][Pp][Uu][Bb]\.[Ee][Pp][Uu][Bb]$//')
        ;;
    *.epub)
        STEM=$(printf '%s' "$BASE" | sed 's/\.[Ee][Pp][Uu][Bb]$//')
        ;;
    *)
        echo "Last saved book is not an EPUB:"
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

# Fallback: if running directly from FAT32 failed with 126, cache in /tmp and retry.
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
    echo "Saved alongside original."
fi
echo ""
echo "Tap OK, then tap Rescan Books to load it!"
exit 0
