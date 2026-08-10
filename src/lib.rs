//! Frust's portable Topcoat-native design system.
//!
//! The crate owns the `--fui-*` tokens, reusable `fui_*` server-rendered
//! components, their portable stylesheet, and the standalone `/ui-gallery`
//! proof route. Applications keep their own chrome and serve [`DESIGN_CSS`]
//! before that chrome stylesheet.

use topcoat::{
    Result,
    context::Cx,
    router::route,
    view::{NodeViewParts, PartsWriter, View, component, view},
};

/// Tokens, portable component rules, and gallery rules.
pub const DESIGN_CSS: &str = include_str!("design.css");

/// The complete public token vocabulary defined by [`DESIGN_CSS`].
pub const DESIGN_TOKENS: &[&str] = &[
    "--fui-amber",
    "--fui-amber-ink",
    "--fui-amber-outline",
    "--fui-amber-strong",
    "--fui-amber-surface-1",
    "--fui-amber-surface-2",
    "--fui-blue",
    "--fui-blue-ink",
    "--fui-blue-outline",
    "--fui-blue-strong",
    "--fui-blue-surface-1",
    "--fui-blue-surface-2",
    "--fui-brand-logo-display",
    "--fui-brand-logo-image",
    "--fui-elevation",
    "--fui-elevation-2",
    "--fui-focus-ring",
    "--fui-font",
    "--fui-font-mono",
    "--fui-font-sans",
    "--fui-green",
    "--fui-green-ink",
    "--fui-green-outline",
    "--fui-green-strong",
    "--fui-green-surface-1",
    "--fui-green-surface-2",
    "--fui-ink-4",
    "--fui-ink-5",
    "--fui-ink-6",
    "--fui-ink-7",
    "--fui-ink-8",
    "--fui-ink-9",
    "--fui-outline-1",
    "--fui-outline-2",
    "--fui-outline-3",
    "--fui-primary-bg",
    "--fui-primary-bg-hover",
    "--fui-primary-fg",
    "--fui-radius",
    "--fui-radius-full",
    "--fui-radius-lg",
    "--fui-radius-md",
    "--fui-radius-sm",
    "--fui-red",
    "--fui-red-ink",
    "--fui-red-outline",
    "--fui-red-strong",
    "--fui-red-surface-1",
    "--fui-red-surface-2",
    "--fui-shadow-lg",
    "--fui-shadow-md",
    "--fui-shadow-sm",
    "--fui-space-1",
    "--fui-space-2",
    "--fui-space-3",
    "--fui-space-4",
    "--fui-space-5",
    "--fui-space-6",
    "--fui-space-8",
    "--fui-surface-1",
    "--fui-surface-2",
    "--fui-surface-3",
    "--fui-surface-4",
    "--fui-surface-base",
    "--fui-text-2xl",
    "--fui-text-2xs",
    "--fui-text-3xl",
    "--fui-text-base",
    "--fui-text-lg",
    "--fui-text-md",
    "--fui-text-sm",
    "--fui-text-xl",
    "--fui-text-xs",
];

// ── Trusted raw markup (inline SVG icons) ───────────────────────────────────
//
// `view!` escapes interpolated text, so SVG source (`<`, `>`, camelCase
// `viewBox`, self-closing `<path/>`) cannot be interpolated as a string. This
// wrapper opts a value out of escaping via `push_str_unescaped`. It is ONLY
// ever handed compile-time `&'static str` constants defined below — never user
// input — so the "trusted markup" contract holds by construction.
struct Raw(&'static str);
impl NodeViewParts for Raw {
    fn into_view_parts(self, _cx: &Cx, parts: &mut PartsWriter<'_>) {
        parts.push_str_unescaped(self.0);
    }
}

/// Wraps icon body paths in the shared `<svg>` open/close (compile-time).
macro_rules! svg_icon {
    ($($body:literal),+ $(,)?) => {
        concat!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" ",
            "viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"currentColor\" ",
            "stroke-width=\"2\" stroke-linecap=\"round\" stroke-linejoin=\"round\">",
            $($body),+,
            "</svg>"
        )
    };
}

/// lucide-style stroke icons (24×24, `stroke="currentColor"` so they inherit
/// the surrounding ink/feedback color). Returns `""` for an unknown name.
fn icon(name: &str) -> &'static str {
    match name {
        "plus" => svg_icon!("<path d=\"M5 12h14\"/><path d=\"M12 5v14\"/>"),
        "search" => svg_icon!("<circle cx=\"11\" cy=\"11\" r=\"8\"/><path d=\"m21 21-4.3-4.3\"/>"),
        "check" => svg_icon!("<path d=\"M20 6 9 17l-5-5\"/>"),
        "x" => svg_icon!("<path d=\"M18 6 6 18\"/><path d=\"m6 6 12 12\"/>"),
        "trash" => svg_icon!(
            "<path d=\"M3 6h18\"/><path d=\"M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6\"/>",
            "<path d=\"M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2\"/>"
        ),
        "info" => svg_icon!(
            "<circle cx=\"12\" cy=\"12\" r=\"10\"/><path d=\"M12 16v-4\"/>",
            "<path d=\"M12 8h.01\"/>"
        ),
        "success" => svg_icon!(
            "<path d=\"M22 11.08V12a10 10 0 1 1-5.93-9.14\"/><path d=\"m9 11 3 3L22 4\"/>"
        ),
        "warning" => svg_icon!(
            "<path d=\"m21.73 18-8-14a2 2 0 0 0-3.48 0l-8 14A2 2 0 0 0 4 21h16a2 2 0 0 0 1.73-3Z\"/>",
            "<path d=\"M12 9v4\"/><path d=\"M12 17h.01\"/>"
        ),
        "danger" => svg_icon!(
            "<circle cx=\"12\" cy=\"12\" r=\"10\"/><path d=\"M12 8v4\"/><path d=\"M12 16h.01\"/>"
        ),
        _ => "",
    }
}

// ── Button ──────────────────────────────────────────────────────────────────

/// `variant`: primary | secondary | ghost | accent | danger.
/// `size`: sm | md | lg. `icon`: a leading icon name (see [`icon`]) or "".
#[component]
pub async fn fui_button(
    #[into] label: String,
    #[default("secondary")] variant: &str,
    #[default("md")] size: &str,
    #[default] icon: &str,
    #[default] block: bool,
    #[default] disabled: bool,
    /// `button` | `submit`. The gallery only ever needed a dead
    /// button; a real Desk form needs to submit.
    #[default("button")]
    kind: &str,
    /// When set, renders an `<a>` styled as a button. The Desk's
    /// actions are forms and navigations — never JS click handlers. Owned,
    /// because every real destination is a `format!`ed path.
    #[default(String::new())]
    #[into]
    href: String,
    #[default] name: &str,
    #[default] value: &str,
) -> Result {
    let mut cls = format!("fui-btn fui-btn--{variant} fui-btn--{size}");
    if block {
        cls.push_str(" fui-btn--block");
    }
    let glyph = self::icon(icon);
    view! {
        if !href.is_empty() {
            <a class=(cls)
                if !disabled { href=(href) }
                if disabled { aria-disabled="true" }
            >
                if !glyph.is_empty() {
                    <span class="fui-btn__icon">(Raw(glyph))</span>
                }
                (label)
            </a>
        } else {
            <button type=(kind) class=(cls) name=(name) value=(value)
                if disabled { disabled="disabled" aria-disabled="true" }
            >
                if !glyph.is_empty() {
                    <span class="fui-btn__icon">(Raw(glyph))</span>
                }
                (label)
            </button>
        }
    }
}

// ── Inputs ──────────────────────────────────────────────────────────────────

#[component]
pub async fn fui_input(
    #[default] name: &str,
    /// Explicit DOM id. Falls back to `name` when unset so a `<label for>` can
    /// target this control even when several controls share a submission name.
    #[default]
    id: &str,
    #[default("text")] kind: &str,
    #[default] placeholder: &str,
    #[default(String::new())]
    #[into]
    value: String,
    #[default] invalid: bool,
    #[default] disabled: bool,
    #[default] required: bool,
    /// `<datalist>` id — the native typeahead affordance for
    /// the server-filtered combobox.
    #[default]
    list: &str,
    #[default] autofocus: bool,
) -> Result {
    let cls = if invalid {
        "fui-input fui-input--invalid"
    } else {
        "fui-input"
    };
    let control_id = if !id.is_empty() { id } else { name };
    view! {
        <input class=(cls) type=(kind) name=(name) placeholder=(placeholder) value=(value)
            if !control_id.is_empty() { id=(control_id) }
            if !list.is_empty() { list=(list) }
            if required { required="required" }
            if autofocus { autofocus="autofocus" }
            if disabled { disabled="disabled" }
        >
    }
}

#[component]
pub async fn fui_textarea(
    #[default] name: &str,
    /// Explicit DOM id; falls back to `name` when unset (see [`fui_input`]).
    #[default]
    id: &str,
    #[default] placeholder: &str,
    #[default] value: &str,
    #[default("3")] rows: &str,
    #[default] invalid: bool,
) -> Result {
    let cls = if invalid {
        "fui-textarea fui-textarea--invalid"
    } else {
        "fui-textarea"
    };
    let control_id = if !id.is_empty() { id } else { name };
    view! {
        <textarea class=(cls) name=(name) placeholder=(placeholder) rows=(rows)
            if !control_id.is_empty() { id=(control_id) }
        >(value)</textarea>
    }
}

/// Options are supplied as child `<option>` nodes.
#[component]
pub async fn fui_select(
    #[default] name: &str,
    /// Explicit DOM id; falls back to `name` when unset (see [`fui_input`]).
    #[default]
    id: &str,
    #[default] invalid: bool,
    child: View,
) -> Result {
    let cls = if invalid {
        "fui-select fui-select--invalid"
    } else {
        "fui-select"
    };
    let control_id = if !id.is_empty() { id } else { name };
    view! {
        <select class=(cls) name=(name)
            if !control_id.is_empty() { id=(control_id) }
        >(child)</select>
    }
}

#[component]
pub async fn fui_checkbox(
    #[into] label: String,
    #[default] name: &str,
    #[default] checked: bool,
    #[default] disabled: bool,
) -> Result {
    view! {
        <label class="fui-check">
            <input type="checkbox" name=(name)
                if checked { checked="checked" }
                if disabled { disabled="disabled" }
            >
            <span>(label)</span>
        </label>
    }
}

// ── Badge ───────────────────────────────────────────────────────────────────

/// `color`: gray | blue | green | red | amber. `style`: subtle | solid | outline.
#[component]
pub async fn fui_badge(
    #[into] label: String,
    #[default("gray")] color: &str,
    #[default("subtle")] style: &str,
    #[default] dot: bool,
    #[default] pill: bool,
) -> Result {
    let mut cls = format!("fui-badge fui-badge--{color}");
    if style != "subtle" {
        cls.push_str(&format!(" fui-badge--{style}"));
    }
    if pill {
        cls.push_str(" fui-badge--pill");
    }
    view! {
        <span class=(cls)>
            if dot { <span class="fui-badge__dot"></span> }
            (label)
        </span>
    }
}

// ── Card / Panel ────────────────────────────────────────────────────────────

#[component]
pub async fn fui_card(
    #[into] title: String,
    #[default(View::empty())] actions: View,
    child: View,
) -> Result {
    view! {
        <div class="fui-card">
            <div class="fui-card__header">
                <span class="fui-card__title">(title)</span>
                <span class="fui-card__actions">(actions)</span>
            </div>
            <div class="fui-card__body">(child)</div>
        </div>
    }
}

// ── FormControl ─────────────────────────────────────────────────────────────

#[component]
pub async fn fui_form_control(
    #[into] label: String,
    #[default] for_id: &str,
    #[default] required: bool,
    #[default] description: &str,
    #[default] error: &str,
    child: View,
) -> Result {
    view! {
        <div class="fui-field">
            <label class="fui-field__label"
                if !for_id.is_empty() { for=(for_id) }
            >
                (label)
                if required { <span class="fui-field__req">"*"</span> }
            </label>
            (child)
            if !description.is_empty() && error.is_empty() {
                <p class="fui-field__desc">(description)</p>
            }
            if !error.is_empty() {
                <p class="fui-field__error">(error)</p>
            }
        </div>
    }
}

// ── ListRow ─────────────────────────────────────────────────────────────────

#[component]
pub async fn fui_list_row(
    #[into] title: String,
    #[default] meta: &str,
    #[default] avatar: &str,
    #[default(View::empty())] trailing: View,
) -> Result {
    view! {
        <div class="fui-listrow">
            if !avatar.is_empty() {
                <span class="fui-listrow__lead">
                    <span class="fui-listrow__avatar">(avatar)</span>
                </span>
            }
            <div class="fui-listrow__main">
                <div class="fui-listrow__title">(title)</div>
                if !meta.is_empty() {
                    <div class="fui-listrow__meta">(meta)</div>
                }
            </div>
            <div class="fui-listrow__trailing">(trailing)</div>
        </div>
    }
}

// ── Alert / Toast ───────────────────────────────────────────────────────────

/// `variant`: info | success | warning | danger.
#[component]
pub async fn fui_alert(
    #[default("info")] variant: &str,
    #[into] title: String,
    child: View,
) -> Result {
    let cls = format!("fui-alert fui-alert--{variant}");
    let glyph = icon(variant);
    view! {
        <div class=(cls) role="alert">
            <span class="fui-alert__icon">(Raw(glyph))</span>
            <div class="fui-alert__body">
                <div class="fui-alert__title">(title)</div>
                <div class="fui-alert__text">(child)</div>
            </div>
        </div>
    }
}

#[component]
pub async fn fui_toast(
    #[default("success")] variant: &str,
    #[into] title: String,
    child: View,
) -> Result {
    let cls = format!("fui-alert fui-toast fui-alert--{variant}");
    let glyph = icon(variant);
    view! {
        <div class=(cls) role="status">
            <span class="fui-alert__icon">(Raw(glyph))</span>
            <div class="fui-alert__body">
                <div class="fui-alert__title">(title)</div>
                <div class="fui-alert__text">(child)</div>
            </div>
        </div>
    }
}

// ── Dialog / Modal (surface — inline preview for the gallery) ────────────────

#[component]
pub async fn fui_dialog(#[into] title: String, #[default] message: &str, child: View) -> Result {
    view! {
        <div class="fui-dialog">
            <div class="fui-dialog__header">
                <span class="fui-dialog__title">(title)</span>
                <button type="button" class="fui-dialog__close" aria-label="Close">
                    <span class="fui-btn__icon">(Raw(icon("x")))</span>
                </button>
            </div>
            if !message.is_empty() {
                <div class="fui-dialog__body">(message)</div>
            }
            <div class="fui-dialog__footer">(child)</div>
        </div>
    }
}

// ── Gallery pane: every component, in one theme ─────────────────────────────

#[component]
async fn gallery_pane(#[default("light")] theme: &str, #[into] label: String) -> Result {
    // Both panes render the same field names, so scope each control's DOM id to
    // the pane's theme: the ids stay unique across the two panes and every
    // `<label for>` targets the control within its own pane.
    let name_id = format!("{theme}-name");
    let priority_id = format!("{theme}-priority");
    let amount_id = format!("{theme}-amount");
    let notes_id = format!("{theme}-notes");
    view! {
        <div class="fui-pane fui-root" data-theme=(theme)>
            <div class="fui-pane__label">(label)</div>
            <div class="fui-pane__body">

                <div class="fui-section">
                    <h3>"Buttons"</h3>
                    <div class="fui-row">
                        fui_button(label: "Primary", variant: "primary")
                        fui_button(label: "Secondary", variant: "secondary")
                        fui_button(label: "Ghost", variant: "ghost")
                        fui_button(label: "Accent", variant: "accent")
                        fui_button(label: "Delete", variant: "danger", icon: "trash")
                    </div>
                    <div class="fui-row" style="margin-top:12px;">
                        fui_button(label: "New", variant: "primary", size: "lg", icon: "plus")
                        fui_button(label: "Search", variant: "secondary", size: "md", icon: "search")
                        fui_button(label: "Small", variant: "secondary", size: "sm")
                        fui_button(label: "Disabled", variant: "primary", disabled: true)
                    </div>
                </div>

                <div class="fui-section">
                    <h3>"Badges"</h3>
                    <div class="fui-row">
                        fui_badge(label: "Draft", color: "gray")
                        fui_badge(label: "Open", color: "blue")
                        fui_badge(label: "Approved", color: "green")
                        fui_badge(label: "Overdue", color: "red")
                        fui_badge(label: "Pending", color: "amber")
                    </div>
                    <div class="fui-row" style="margin-top:10px;">
                        fui_badge(label: "Live", color: "green", dot: true, pill: true)
                        fui_badge(label: "Solid", color: "blue", style: "solid")
                        fui_badge(label: "Outline", color: "red", style: "outline")
                        fui_badge(label: "Solid", color: "gray", style: "solid", pill: true)
                    </div>
                </div>

                <div class="fui-section">
                    <h3>"Form controls"</h3>
                    <div class="fui-stack">
                        fui_form_control(
                            label: "Full name",
                            for_id: &name_id,
                            required: true,
                            description: "As it appears on official documents.",
                            fui_input(name: "name", id: &name_id, placeholder: "Jane Cooper")
                        )
                        fui_form_control(
                            label: "Priority",
                            for_id: &priority_id,
                            fui_select(
                                name: "priority",
                                id: &priority_id,
                                <option>"Low"</option>
                                <option>"Medium"</option>
                                <option>"High"</option>
                            )
                        )
                        fui_form_control(
                            label: "Amount",
                            for_id: &amount_id,
                            error: "Enter a value greater than zero.",
                            fui_input(name: "amount", id: &amount_id, value: "0.00", invalid: true)
                        )
                        fui_form_control(
                            label: "Notes",
                            for_id: &notes_id,
                            fui_textarea(name: "notes", id: &notes_id, placeholder: "Add a note…", rows: "3")
                        )
                        fui_checkbox(label: "Email me a copy of this receipt", checked: true)
                        fui_checkbox(label: "Subscribe to weekly digest (disabled)", disabled: true)
                    </div>
                </div>

                <div class="fui-section">
                    <h3>"Card"</h3>
                    fui_card(
                        title: "Invoice INV-0042",
                        actions: view! { fui_button(label: "Edit", variant: "secondary", size: "sm") }?,
                        <div class="fui-row" style="justify-content:space-between;">
                            <span class="fui-muted">"Billed to Acme Corp · Due 30 Jul"</span>
                            fui_badge(label: "Unpaid", color: "amber")
                        </div>
                        <hr style="margin:14px 0;">
                        <div class="fui-row" style="justify-content:space-between;">
                            <span>"Total"</span>
                            <strong>"AR 101.96"</strong>
                        </div>
                    )
                </div>

                <div class="fui-section">
                    <h3>"List rows"</h3>
                    <div class="fui-list">
                        fui_list_row(
                            title: "Purchase Order PO-1001",
                            meta: "Raised by clerk · 2h ago",
                            avatar: "PO",
                            trailing: view! { fui_badge(label: "Draft", color: "gray") }?
                        )
                        fui_list_row(
                            title: "Travel Claim TC-2043",
                            meta: "Awaiting manager approval",
                            avatar: "TC",
                            trailing: view! { fui_badge(label: "Open", color: "blue") }?
                        )
                        fui_list_row(
                            title: "Expense EXP-9915",
                            meta: "Approved · posted to ledger",
                            avatar: "EX",
                            trailing: view! { fui_badge(label: "Done", color: "green", dot: true) }?
                        )
                    </div>
                </div>

                <div class="fui-section">
                    <h3>"Alerts & toast"</h3>
                    <div class="fui-stack fui-stack--tight">
                        fui_alert(variant: "info", title: "Heads up",
                            "This document is read-only while it is locked.")
                        fui_alert(variant: "success", title: "Saved",
                            "Your changes were written to the ledger.")
                        fui_alert(variant: "warning", title: "Rollup is stale",
                            "Figures reflect the last worker pass, not this second.")
                        fui_alert(variant: "danger", title: "Rejected by a validation rule",
                            "Amount must be greater than zero.")
                        fui_toast(variant: "success", title: "Document submitted",
                            "PO-1001 moved to Approved.")
                    </div>
                </div>

                <div class="fui-section">
                    <h3>"Dialog"</h3>
                    <div class="fui-dialog-preview">
                        fui_dialog(
                            title: "Delete this document?",
                            message: "This cannot be undone. The record and its history will be removed from the list.",
                            fui_button(label: "Cancel", variant: "secondary", size: "sm")
                            fui_button(label: "Delete", variant: "danger", size: "sm", icon: "trash")
                        )
                    </div>
                </div>

            </div>
        </div>
    }
}

// ── The gallery route (standalone full document; no Desk layout) ────────────

#[route(GET "/ui-gallery")]
async fn ui_gallery(cx: &Cx) -> Result {
    view! { cx =>
        <!DOCTYPE html>
        <html lang="en">
            <head>
                <meta charset="utf-8">
                <meta name="viewport" content="width=device-width, initial-scale=1">
                <title>"Frust UI — Gallery"</title>
                <link rel="preconnect" href="https://fonts.googleapis.com">
                <link rel="preconnect" href="https://fonts.gstatic.com" crossorigin="crossorigin">
                <link rel="stylesheet" href="https://fonts.googleapis.com/css2?family=Inter:wght@400;500;600;700&display=swap">
                <style>(Raw(DESIGN_CSS))</style>
            </head>
            <body class="fui-gallery">
                <div class="fui-gallery__bar">
                    <h1>"Frust UI"</h1>
                    <span class="fui-gallery__sub">"frappe-ui language · Topcoat-native · Frust UI foundation"</span>
                </div>
                <div class="fui-gallery__grid">
                    gallery_pane(theme: "light", label: "Light")
                    gallery_pane(theme: "dark", label: "Dark")
                </div>
            </body>
        </html>
    }
}

/// Reusable server-rendered components.
pub mod components {
    pub use super::{
        fui_alert, fui_badge, fui_button, fui_card, fui_checkbox, fui_dialog, fui_form_control,
        fui_input, fui_list_row, fui_select, fui_textarea, fui_toast,
    };
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use super::{DESIGN_CSS, DESIGN_TOKENS};

    const COMPONENTS_RS: &str = include_str!("lib.rs");

    #[test]
    fn portable_custom_properties_referenced_are_defined() {
        let defined = defined_properties(DESIGN_CSS);
        let missing = referenced_properties(DESIGN_CSS)
            .difference(&defined)
            .copied()
            .collect::<Vec<_>>();
        assert!(
            missing.is_empty(),
            "portable custom properties referenced but never defined: {missing:?}"
        );
    }

    #[test]
    fn portable_component_classes_referenced_are_defined() {
        let defined = defined_classes(DESIGN_CSS);
        let referenced = literal_classes(COMPONENTS_RS);
        let missing = referenced.difference(&defined).cloned().collect::<Vec<_>>();
        assert!(
            missing.is_empty(),
            "portable component classes referenced by Rust but absent from DESIGN_CSS: {missing:?}"
        );
    }

    #[test]
    fn exported_token_set_matches_the_stylesheet() {
        let defined = defined_properties(DESIGN_CSS);
        let exported = DESIGN_TOKENS.iter().copied().collect::<BTreeSet<_>>();
        assert_eq!(exported, defined, "DESIGN_TOKENS drifted from DESIGN_CSS");
    }

    #[test]
    fn gallery_variant_literals_have_portable_modifiers() {
        let mut missing = Vec::new();
        for (component, function, parameter) in [
            ("fui-btn", "fui_button", "variant"),
            ("fui-alert", "fui_alert", "variant"),
            ("fui-badge", "fui_badge", "color"),
        ] {
            let defined = defined_modifiers(DESIGN_CSS, component);
            for value in call_site_args(COMPONENTS_RS, function, parameter) {
                if !defined.contains(&value) {
                    missing.push(format!(
                        "{function}({parameter}: {value:?}) has no .{component}--{value}"
                    ));
                }
            }
        }
        missing.sort();
        missing.dedup();
        assert!(missing.is_empty(), "{}", missing.join("\n"));
    }

    #[test]
    fn preferred_dark_tokens_match_explicit_dark_tokens() {
        let explicit = declared_properties(selector_block(DESIGN_CSS, "\n[data-theme=\"dark\"] {"));
        let preferred = declared_properties(selector_block(
            DESIGN_CSS,
            "\n  :root:not([data-theme=\"light\"]) {",
        ));
        assert!(
            !explicit.is_empty(),
            "explicit dark theme defines no tokens"
        );
        assert_eq!(preferred, explicit);
    }

    fn defined_properties(css: &str) -> BTreeSet<&str> {
        css.lines()
            .filter_map(|line| {
                let declaration = line.trim().strip_prefix("--fui-")?;
                let end = declaration.find(':')?;
                Some(&line.trim()[..end + 6])
            })
            .collect()
    }

    fn referenced_properties(css: &str) -> BTreeSet<&str> {
        let mut referenced = BTreeSet::new();
        let mut rest = css;
        while let Some(index) = rest.find("var(--fui-") {
            let property = &rest[index + 4..];
            let end = property
                .find(|ch: char| ch == ',' || ch == ')' || ch.is_whitespace())
                .unwrap_or(property.len());
            referenced.insert(&property[..end]);
            rest = &property[end..];
        }
        referenced
    }

    fn without_comments(css: &str) -> String {
        let mut clean = String::with_capacity(css.len());
        let mut rest = css;
        while let Some(open) = rest.find("/*") {
            clean.push_str(&rest[..open]);
            let after_open = &rest[open + 2..];
            if let Some(close) = after_open.find("*/") {
                rest = &after_open[close + 2..];
            } else {
                rest = "";
            }
        }
        clean.push_str(rest);
        clean
    }

    fn defined_classes(css: &str) -> BTreeSet<String> {
        let css = without_comments(css);
        let mut classes = BTreeSet::new();
        let mut rest = css.as_str();
        while let Some(index) = rest.find(".fui-") {
            let class = &rest[index + 1..];
            let end = class
                .find(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '-' || ch == '_'))
                .unwrap_or(class.len());
            classes.insert(class[..end].to_string());
            rest = &class[end..];
        }
        classes
    }

    fn literal_classes(source: &str) -> BTreeSet<String> {
        let mut classes = BTreeSet::new();
        let mut rest = source;
        while let Some(index) = rest.find("class=\"") {
            let value = &rest[index + 7..];
            let Some(end) = value.find('"') else { break };
            classes.extend(
                value[..end]
                    .split_ascii_whitespace()
                    .filter(|class| class.starts_with("fui-"))
                    .map(str::to_owned),
            );
            rest = &value[end + 1..];
        }
        classes
    }

    fn selector_block<'a>(css: &'a str, selector: &str) -> &'a str {
        let selector_start = css
            .find(selector)
            .unwrap_or_else(|| panic!("missing selector {selector}"));
        let open = css[selector_start..]
            .find('{')
            .map(|offset| selector_start + offset)
            .unwrap_or_else(|| panic!("selector {selector} has no block"));
        let mut depth = 0usize;
        for (offset, character) in css[open..].char_indices() {
            match character {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        return &css[open + 1..open + offset];
                    }
                }
                _ => {}
            }
        }
        panic!("selector {selector} has an unterminated block")
    }

    fn declared_properties(block: &str) -> BTreeMap<&str, &str> {
        block
            .lines()
            .filter_map(|line| {
                let declaration = line.trim().strip_prefix("--")?;
                let (name, value) = declaration.split_once(':')?;
                Some((name, value.trim().trim_end_matches(';')))
            })
            .collect()
    }

    fn defined_modifiers(css: &str, component: &str) -> BTreeSet<String> {
        let needle = format!(".{component}--");
        let mut modifiers = BTreeSet::new();
        let mut rest = css;
        while let Some(index) = rest.find(&needle) {
            let value = &rest[index + needle.len()..];
            let end = value
                .find(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '-'))
                .unwrap_or(value.len());
            modifiers.insert(value[..end].to_owned());
            rest = &value[end..];
        }
        modifiers
    }

    fn call_site_args(source: &str, function: &str, parameter: &str) -> Vec<String> {
        let mut values = Vec::new();
        let needle = format!("{function}(");
        let mut from = 0;
        while let Some(index) = source[from..].find(&needle) {
            let open = from + index + needle.len();
            let mut depth = 1usize;
            let mut end = open;
            let mut quoted = false;
            let mut escaped = false;
            for (offset, character) in source[open..].char_indices() {
                if quoted {
                    if escaped {
                        escaped = false;
                    } else if character == '\\' {
                        escaped = true;
                    } else if character == '"' {
                        quoted = false;
                    }
                    continue;
                }
                match character {
                    '"' => quoted = true,
                    '(' => depth += 1,
                    ')' => {
                        depth -= 1;
                        if depth == 0 {
                            end = open + offset;
                            break;
                        }
                    }
                    _ => {}
                }
            }
            if let Some(value) = outer_literal_arg(&source[open..end], parameter) {
                values.push(value);
            }
            from = open;
        }
        values
    }

    fn outer_literal_arg(arguments: &str, parameter: &str) -> Option<String> {
        let needle = format!("{parameter}: \"");
        let mut depth = 0usize;
        let mut quoted = false;
        let mut escaped = false;
        for (index, character) in arguments.char_indices() {
            if quoted {
                if escaped {
                    escaped = false;
                } else if character == '\\' {
                    escaped = true;
                } else if character == '"' {
                    quoted = false;
                }
                continue;
            }
            match character {
                '"' => quoted = true,
                '(' => depth += 1,
                ')' => depth = depth.saturating_sub(1),
                _ if depth == 0 && arguments[index..].starts_with(&needle) => {
                    let after = &arguments[index + needle.len()..];
                    let mut escaped = false;
                    let end = after.char_indices().find_map(|(offset, character)| {
                        if escaped {
                            escaped = false;
                            None
                        } else if character == '\\' {
                            escaped = true;
                            None
                        } else if character == '"' {
                            Some(offset)
                        } else {
                            None
                        }
                    })?;
                    return Some(after[..end].to_owned());
                }
                _ => {}
            }
        }
        None
    }
}
