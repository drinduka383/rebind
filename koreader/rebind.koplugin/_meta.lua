local _ = require("gettext")

return {
    name = "rebind",
    fullname = _("Rebind — EPUB Structural Repair"),
    description = _(
        "Diagnoses and repairs exploded footnote files, broken EPUB 3 pop-up footnotes, "
            .. "and progress-bloating indexes/backmatter directly from KOReader."
    ),
}
