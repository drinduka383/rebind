use crate::diagnose::{BackmatterRecommendation, DiagnosisReport};
use crate::error::PlanError;
use crate::graph::BookGraph;
use crate::types::{ArchivePath, SpineIdx, TargetFormat};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// How footnotes/endnotes should be structured in the rebound book.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FootnoteMode {
    /// Relocate each chapter's notes to an EPUB 3 `<section epub:type="footnotes">` of
    /// `<aside epub:type="footnote">` elements at the end of that chapter (zero end-of-book
    /// bloat + native pop-ups on Kobo `KePub`, `KOReader`, Apple Books, Kindle, Foliate).
    PopupEndOfChapter,
    /// Consolidate exploded/scattered notes into a single compact `notes.xhtml` appendix
    /// with proper EPUB 3 `<aside epub:type="footnote">` markup.
    PopupSingleAppendix,
    /// Remove footnotes and strip footnote trigger links while preserving verse numbers untouched.
    StripFootnotes,
    /// Leave footnote files untouched.
    KeepAsIs,
}

/// Visual/touch-target enhancement applied ONLY to verified footnote trigger links.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TapTargetStyle {
    /// Wraps bare single-character triggers in subtle brackets (e.g. `[a]`) with generous touch padding.
    Bracketed,
    /// Adds a clean underline + touch padding without altering text.
    Underlined,
    /// Leave trigger text/styling unchanged.
    Unchanged,
}

/// Per-item action for a trailing backmatter section (e.g., Index, Bibliography, Preview).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackmatterAction {
    Keep,
    Remove,
    MoveToFront,
}

/// Base font-size multiplier injected into Kobo `KePub` (`#book-inner`) CSS.
///
/// Kobo's `WebKit` `KePub` engine renders text at 96 DPI while Kobo's Adobe RMSDK
/// engine (plain `.epub`) renders at 144 DPI (`144 / 96 = 1.5x`). Readers whose Kobo
/// library mixes regular `.epub`s / PDFs with `.kepub.epub`s can pick `MatchEpub`
/// (`1.5em`) so `KePub`s match their existing font-slider setting without readjustment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KepubFontScale {
    /// Keep Kobo's native `KePub` baseline (`1.0x`, matching Kobo Store `KePub`s).
    #[default]
    Native,
    /// Scale `#book-inner` by `1.5em` to match Kobo's plain `.epub` (Adobe RMSDK) size.
    MatchEpub,
    /// Custom percentage scale (clamped to `50..=250`, e.g. `135` -> `1.35em`).
    CustomPercent(u16),
}

impl KepubFontScale {
    /// CSS `font-size` value to inject on `body > div#book-columns > div#book-inner`,
    /// or `None` when no scaling override is needed (`100%` / `Native`).
    pub fn css_font_size_em(self) -> Option<String> {
        let pct = match self {
            Self::Native => 100,
            Self::MatchEpub => 150,
            Self::CustomPercent(raw) => raw.clamp(50, 250),
        };
        if pct == 100 {
            return None;
        }
        let whole = pct / 100;
        let frac = pct % 100;
        if frac == 0 {
            Some(format!("{whole}em"))
        } else if frac.is_multiple_of(10) {
            Some(format!("{whole}.{}em", frac / 10))
        } else {
            Some(format!("{whole}.{frac:02}em"))
        }
    }
}

/// User-selected repair policy (input to `Book<Diagnosed>::plan`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FixPolicy {
    pub footnote_mode: FootnoteMode,
    pub tap_target_style: TapTargetStyle,
    /// Per-spine-index override for detected backmatter items.
    #[serde(default)]
    pub backmatter_actions: BTreeMap<SpineIdx, BackmatterAction>,
    /// Upgrade OPF to EPUB 3.0 + synthesize `nav.xhtml` (retaining `toc.ncx` fallback).
    pub upgrade_to_epub3: bool,
    /// Clean up broken internal links, empty `calibre_pb_*` spacer divs, and fixed-px CSS rules.
    pub fix_hygiene: bool,
    /// Target output format (universal EPUB 3 or Kobo `.kepub.epub`).
    pub target_format: TargetFormat,
    /// Optional Kobo `KePub` font-scale adjustment (ignored for plain EPUB 3 output).
    #[serde(default)]
    pub kepub_font_scale: KepubFontScale,
}

impl FixPolicy {
    /// Smart, safe defaults derived directly from a `DiagnosisReport`.
    ///
    /// - Consolidates exploded/legacy footnotes into per-chapter EPUB 3 pop-ups.
    /// - Removes high-confidence print-style Indexes / Ads / Previews so the final
    ///   content chapter is literally the last page of the book (100% Finished!).
    /// - Keeps ambiguous / low-confidence backmatter untouched unless user opts in.
    pub fn recommended_for(report: &DiagnosisReport, target_format: TargetFormat) -> Self {
        let mut backmatter_actions = BTreeMap::new();
        for item in &report.backmatter_candidates {
            let action = match item.recommended_action {
                BackmatterRecommendation::Remove => BackmatterAction::Remove,
                BackmatterRecommendation::MoveToFront => BackmatterAction::MoveToFront,
                BackmatterRecommendation::Keep => BackmatterAction::Keep,
            };
            backmatter_actions.insert(item.spine_idx, action);
        }

        let footnote_mode = if !report.exploded_footnote_files.is_empty()
            || !report.footnote_relations.is_empty()
        {
            FootnoteMode::PopupSingleAppendix
        } else {
            FootnoteMode::KeepAsIs
        };

        Self {
            footnote_mode,
            tap_target_style: TapTargetStyle::Bracketed,
            backmatter_actions,
            upgrade_to_epub3: true,
            fix_hygiene: true,
            target_format,
            kepub_font_scale: KepubFontScale::Native,
        }
    }

    /// Conservative preset: repairs footnotes & hygiene only, never removes backmatter.
    pub fn conservative(target_format: TargetFormat) -> Self {
        Self {
            footnote_mode: FootnoteMode::PopupSingleAppendix,
            tap_target_style: TapTargetStyle::Bracketed,
            backmatter_actions: BTreeMap::new(),
            upgrade_to_epub3: true,
            fix_hygiene: true,
            target_format,
            kepub_font_scale: KepubFontScale::Native,
        }
    }
}

/// Validated, conflict-free execution plan produced by `Book<Diagnosed>::plan`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FixPlan {
    pub footnote_mode: FootnoteMode,
    pub tap_target_style: TapTargetStyle,
    pub remove_spine_paths: BTreeSet<ArchivePath>,
    pub move_to_front_paths: Vec<ArchivePath>,
    pub upgrade_to_epub3: bool,
    pub fix_hygiene: bool,
    pub target_format: TargetFormat,
    #[serde(default)]
    pub kepub_font_scale: KepubFontScale,
    /// Explicit human-readable list of planned actions for CLI/Web/KOReader preview.
    pub steps_preview: Vec<String>,
}

/// Validate `FixPolicy` against `BookGraph` + `DiagnosisReport` and construct a conflict-free `FixPlan`.
pub fn build_fix_plan(
    graph: &BookGraph,
    report: &DiagnosisReport,
    policy: &FixPolicy,
) -> Result<FixPlan, PlanError> {
    let spine_len = graph.spine_profiles.len();
    let mut remove_spine_paths = BTreeSet::new();
    let mut move_to_front_paths = Vec::new();

    for (&spine_idx, &action) in &policy.backmatter_actions {
        let Some(profile) = graph.spine_profiles.get(spine_idx.0) else {
            return Err(PlanError::InvalidSpineIndex(spine_idx));
        };
        match action {
            BackmatterAction::Keep => {}
            BackmatterAction::Remove => {
                remove_spine_paths.insert(profile.path.clone());
            }
            BackmatterAction::MoveToFront => {
                move_to_front_paths.push(profile.path.clone());
            }
        }
    }

    // Guard against removing every surviving body chapter.
    let exploded_set: BTreeSet<&ArchivePath> = report.exploded_footnote_files.iter().collect();
    let surviving_body = graph
        .spine_profiles
        .iter()
        .filter(|p| {
            !exploded_set.contains(&p.path)
                && !remove_spine_paths.contains(&p.path)
                && p.char_count > 0
        })
        .count();

    if spine_len > 0 && surviving_body == 0 {
        return Err(PlanError::RemovesAllBodyContent);
    }

    // Resolve policy conflicts deterministically:
    // If footnotes are stripped or kept as-is, tap-target styling becomes Unchanged.
    let effective_tap_style = match policy.footnote_mode {
        FootnoteMode::PopupEndOfChapter | FootnoteMode::PopupSingleAppendix => {
            policy.tap_target_style
        }
        FootnoteMode::StripFootnotes | FootnoteMode::KeepAsIs => TapTargetStyle::Unchanged,
    };

    let mut steps_preview = Vec::new();
    match policy.footnote_mode {
        FootnoteMode::PopupEndOfChapter if !report.footnote_relations.is_empty() => {
            steps_preview.push(format!(
                "Relocate & upgrade {} footnote(s) into per-chapter EPUB 3 pop-up <aside> blocks (removing {} exploded file(s))",
                report.footnote_relations.len(),
                report.exploded_footnote_files.len()
            ));
        }
        FootnoteMode::PopupSingleAppendix if !report.footnote_relations.is_empty() => {
            steps_preview.push(format!(
                "Move {} footnote(s) into a single non-linear (linear=\"no\") EPUB 3 pop-up notes file (removing {} exploded file(s), 0 footnote pages between chapters)",
                report.footnote_relations.len(),
                report.exploded_footnote_files.len()
            ));
        }
        FootnoteMode::StripFootnotes if !report.footnote_relations.is_empty() => {
            steps_preview.push(format!(
                "Strip {} footnote link(s) and remove {} footnote file(s) while keeping verse numbers intact",
                report.footnote_relations.len(),
                report.exploded_footnote_files.len()
            ));
        }
        _ => {}
    }

    if !remove_spine_paths.is_empty() {
        steps_preview.push(format!(
            "Remove {} selected backmatter/index file(s) and prune dangling TOC/link references",
            remove_spine_paths.len()
        ));
    }
    if !move_to_front_paths.is_empty() {
        steps_preview.push(format!(
            "Move {} backmatter file(s) ahead of main body so final chapter ends at 100%",
            move_to_front_paths.len()
        ));
    }
    if policy.upgrade_to_epub3 {
        steps_preview.push("Upgrade package to EPUB 3.0 with nav.xhtml + NCX fallback".to_owned());
    }
    if policy.fix_hygiene {
        steps_preview.push(
            "Fix broken internal links, Calibre spacer divs, and fixed-pixel CSS rules".to_owned(),
        );
    }
    if policy.target_format == TargetFormat::Kepub {
        if let Some(em) = policy.kepub_font_scale.css_font_size_em() {
            steps_preview.push(format!(
                "Emit Kobo .kepub.epub with DOM-safe koboSpan markup + {em} base font scale"
            ));
        } else {
            steps_preview
                .push("Emit Kobo .kepub.epub with DOM-safe koboSpan sentence markup".to_owned());
        }
    }

    Ok(FixPlan {
        footnote_mode: policy.footnote_mode,
        tap_target_style: effective_tap_style,
        remove_spine_paths,
        move_to_front_paths,
        upgrade_to_epub3: policy.upgrade_to_epub3,
        fix_hygiene: policy.fix_hygiene,
        target_format: policy.target_format,
        kepub_font_scale: policy.kepub_font_scale,
        steps_preview,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kepub_font_scale_formats_clean_em_strings() {
        assert_eq!(KepubFontScale::Native.css_font_size_em(), None);
        assert_eq!(
            KepubFontScale::MatchEpub.css_font_size_em().as_deref(),
            Some("1.5em")
        );
        assert_eq!(KepubFontScale::CustomPercent(100).css_font_size_em(), None);
        assert_eq!(
            KepubFontScale::CustomPercent(135)
                .css_font_size_em()
                .as_deref(),
            Some("1.35em")
        );
        assert_eq!(
            KepubFontScale::CustomPercent(200)
                .css_font_size_em()
                .as_deref(),
            Some("2em")
        );
        // Out-of-range values clamp safely.
        assert_eq!(
            KepubFontScale::CustomPercent(10)
                .css_font_size_em()
                .as_deref(),
            Some("0.5em")
        );
        assert_eq!(
            KepubFontScale::CustomPercent(999)
                .css_font_size_em()
                .as_deref(),
            Some("2.5em")
        );
    }
}
