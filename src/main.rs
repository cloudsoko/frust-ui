//! Desk v1 (WO-009) — the product's face on the hardened kernel.
//!
//! Graduated from the WO-002 proof-harness. The Desk is a pure renderer of
//! (DocType metadata, record JSON) per ADR-004's headless contract, and a
//! CLIENT of the kernel REST surface — every byte of data it shows or writes
//! travels through `frust serve` under the acting user's session token. No
//! root SQL, no direct SurrealDB, no role headers (WO-009 criterion 1).
//!
//! v1 boundaries (standing): list refresh is polling (meta-refresh) until
//! Topcoat ships push; no spreadsheet grids; dependent-field logic would be
//! client-side per ADR-007 — the v1 field set has none, so no runtime
//! signals are used at all. Every interaction is one kernel round-trip.

use futures_core::Stream;
use serde::Deserialize;
use topcoat::{
    Result,
    context::Cx,
    cookie::{Cookie, Cookies, RouterBuilderCookieExt, cookies},
    router::{
        IntoResponse, Response, Router, RouterBuilderDiscoverExt, layout, page,
        path_param, query_params, route,
        // v0.5.0 namespaced the content types under `content::` (the router
        // root no longer globs them out); `Wasm` is still ours.
        content::{
            Form, Js, Wasm,
            sse::{Event, KeepAlive, Sse},
        },
        error::{SeeOther, bad_request, internal_server_error, redirect, see_other},
    },
    runtime::{Decimal, Signal, SignalDeclaration},
    view::{component, view},
};

// WO-037 (additive): the Frust UI design-system module — new `#[component]`s,
// a `/frust-ui.css` asset route, and a standalone `/ui-gallery` proof route,
// all auto-registered by `.discover()`. Touches no existing page handler.
mod frust_ui;

#[tokio::main]
async fn main() {
    // no asset bundle, no client runtime: Desk v1 is fully server-rendered
    // (zero signals/shards — the v1 field set has no dependent fields)
    topcoat::start(Router::builder().cookies().discover().build()).await.unwrap();
}

// ── Kernel client ───────────────────────────────────────────────────────────

mod kernel {
    pub fn base() -> String {
        std::env::var("FRUST_KERNEL").unwrap_or_else(|_| "http://127.0.0.1:8790".into())
    }

    /// One kernel call. Non-2xx comes back as Ok((code, body)) so callers
    /// can render typed errors as user-facing messages.
    pub fn call(token: Option<&str>, route: &str, body: &serde_json::Value) -> (u16, serde_json::Value) {
        let agent: ureq::Agent = ureq::Agent::config_builder().http_status_as_error(false).build().into();
        let mut req = agent.post(format!("{}{}", base(), route));
        if let Some(t) = token {
            req = req.header("Authorization", &format!("Bearer {t}"));
        }
        match req.send(body.to_string()) {
            Ok(mut r) => {
                let code = r.status().as_u16();
                let parsed = r.body_mut().read_json().unwrap_or(serde_json::json!({}));
                (code, parsed)
            }
            Err(e) => (502, serde_json::json!({ "error": { "kind": "transport", "detail": e.to_string() } })),
        }
    }

    /// Typed kernel errors -> user-facing words. Engine internals stay out
    /// of the DOM (ADR-007 hygiene): machine codes are translated, raw DB
    /// wording is dropped.
    pub fn friendly(code: u16, body: &serde_json::Value) -> String {
        let err = body.get("error").cloned().unwrap_or_default();
        let kind = err.get("kind").and_then(|k| k.as_str()).unwrap_or("");
        let detail = err.get("detail").and_then(|d| d.as_str()).unwrap_or("");
        match kind {
            "hook-rejected" => format!(
                "Rejected by a validation rule: {}",
                err.get("message").and_then(|m| m.as_str()).unwrap_or("the document was not accepted")
            ),
            "identity-unresolved" => "Your identity could not be resolved — contact an administrator.".into(),
            "permission-denied" if code == 401 => "Your session has expired — please log in again.".into(),
            "permission-denied" => "You don't have permission to do that.".into(),
            "field-not-readable" => "You don't have permission to see one of those fields.".into(),
            "unknown-doctype" => "That DocType does not exist.".into(),
            "invalid-value" => format!("Invalid input: {detail}"),
            "write-conflict-exhausted" => "The system is busy — please try again.".into(),
            "db" if detail.contains("FRUST:E_DOCSTATUS:RESURRECTION") => {
                "This document is cancelled; it can never be edited again.".into()
            }
            "db" if detail.contains("FRUST:E_DOCSTATUS") => {
                "That lifecycle transition is not allowed.".into()
            }
            // WO-031: the workflow judge's refusal. `detail` is already
            // user-facing prose ("'Approve' from 'Draft' requires role
            // manager; you are 'clerk'"); the FRUST:E_WORKFLOW code stays in
            // `code`, out of the message (ADR-007 hygiene).
            "workflow-denied" => detail.to_string(),
            "db" if detail.contains("FRUST:E_IDENTITY_UNRESOLVED") => {
                "Your identity could not be resolved — contact an administrator.".into()
            }
            _ => "Something went wrong on the server.".into(),
        }
    }
}

// ── Session (kernel-owned; the Desk only carries the cookie) ────────────────

#[derive(Clone)]
struct Session {
    token: String,
    user: String,
    role: String,
}

fn session(cx: &Cx) -> Option<Session> {
    let jar = cookies(cx);
    Some(Session {
        token: jar.get("frust_session")?.value().to_string(),
        user: jar.get("frust_user").map(|c| c.value().to_string()).unwrap_or_default(),
        role: jar.get("frust_role").map(|c| c.value().to_string()).unwrap_or_default(),
    })
}

fn require_session(cx: &Cx) -> Result<Session, topcoat::Error> {
    session(cx).ok_or_else(|| redirect("/login").into())
}

fn err500(msg: impl std::fmt::Display) -> topcoat::Error {
    internal_server_error(std::io::Error::other(msg.to_string())).into()
}

// ── Flash messages (one-shot, cookie-carried) ───────────────────────────────
// POST handlers answer 303 See Other (a 307 would replay the POST against a
// GET page); friendly error text rides a flash cookie the layout renders
// once and clears.

fn pct_encode(s: &str) -> String {
    s.bytes()
        .flat_map(|b| {
            if b.is_ascii_alphanumeric() {
                vec![b as char]
            } else {
                format!("%{b:02X}").chars().collect()
            }
        })
        .collect()
}

fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or(""), 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn flash(cx: &Cx, msg: &str) {
    cookies(cx).add(Cookie::build(("frust_flash", pct_encode(msg))).path("/").build());
}

fn take_flash(cx: &Cx) -> Option<String> {
    let jar = cookies(cx);
    let msg = jar.get("frust_flash").map(|c| pct_decode(c.value()));
    if msg.is_some() {
        jar.remove(Cookie::build(("frust_flash", "")).path("/").build());
    }
    msg.filter(|m| !m.is_empty())
}

// ── DocType metadata (from the kernel, at request time) ─────────────────────

#[derive(Debug, Clone, Deserialize)]
struct DocType {
    name: String,
    #[serde(default)]
    label: String,
    #[serde(default)]
    submittable: bool,
    #[serde(default)]
    fields: Vec<DocField>,
    #[serde(default)]
    aggregates: Vec<Aggregate>,
    /// WO-017: Tier-2 client script, metadata like everything else. Its
    /// presence is the ONLY thing that loads the 4 MB engine — see
    /// `form_page`. Absent or blank means a scriptless form, which must
    /// never pay for the engine in requests or bytes.
    #[serde(default)]
    client_script: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct DocField {
    fieldname: String,
    #[serde(default)]
    label: String,
    #[serde(default)]
    fieldtype: String,
    #[serde(default)]
    required: bool,
    #[serde(default)]
    options: Vec<String>,
    /// Editable while docstatus = 1 (the Frappe allow-on-submit convention).
    #[serde(default)]
    allow_on_submit: bool,
    // ── WO-014: declarative client behaviour (metadata, not code) ──
    #[serde(default)]
    depends_on: Option<Rule>,
    #[serde(default)]
    read_only_when: Option<Rule>,
    #[serde(default)]
    required_when: Option<Rule>,
    #[serde(default)]
    invalid_when: Option<Rule>,
    #[serde(default)]
    fetch_from: Option<FetchFrom>,
}

/// One declarative rule: `field <op> value`. Compiled at render time into a
/// runtime expression over the source field's signal.
#[derive(Debug, Clone, Deserialize)]
struct Rule {
    field: String,
    op: String,
    #[serde(default)]
    value: Option<String>,
    #[serde(default)]
    message: Option<String>,
}

impl Rule {
    fn target(&self) -> String {
        self.value.clone().unwrap_or_default()
    }
    fn text(&self) -> String {
        self.message.clone().unwrap_or_else(|| "Not allowed".to_string())
    }
}

#[derive(Debug, Clone, Deserialize)]
struct FetchFrom {
    source: String,
    doctype: String,
    field: String,
}

#[derive(Debug, Clone, Deserialize)]
struct Aggregate {
    kind: String,
    rollup: String,
    #[serde(default)]
    metrics: Vec<MetricSpec>,
}

#[derive(Debug, Clone, Deserialize)]
struct MetricSpec {
    name: String,
    #[serde(default)]
    #[allow(dead_code)]
    field: String,
}

impl DocType {
    fn label_or_name(&self) -> String {
        if self.label.is_empty() { self.name.replace('_', " ") } else { self.label.clone() }
    }

    /// The lazy-load gate. A DocType with no script is indistinguishable, on
    /// the wire, from a Desk that has no script engine at all.
    fn script(&self) -> Option<&str> {
        self.client_script.as_deref().map(str::trim).filter(|s| !s.is_empty())
    }
}

impl DocField {
    fn label_or_name(&self) -> String {
        if self.label.is_empty() { self.fieldname.replace('_', " ") } else { self.label.clone() }
    }
}

fn meta_list(s: &Session) -> anyhow::Result<Vec<DocType>> {
    let (code, body) = kernel::call(Some(&s.token), "/meta", &serde_json::json!({}));
    anyhow::ensure!(code == 200, "meta list: {code}");
    Ok(serde_json::from_value(body["doctypes"].clone()).unwrap_or_default())
}

fn meta_one(s: &Session, name: &str) -> anyhow::Result<DocType> {
    let (code, body) = kernel::call(Some(&s.token), &format!("/meta/{name}"), &serde_json::json!({}));
    anyhow::ensure!(code == 200, "meta {name}: {code}");
    Ok(serde_json::from_value(body["doctype"].clone())?)
}

/// WO-015: how many blank rows a child table offers beyond what exists.
/// Rows are pre-rendered (with their signals) and REVEALED by "Add row" —
/// no client-side DOM creation, so every row is fully reactive from the
/// first paint. Deliberately small: this is a line editor, not a grid.
const SPARE_ROWS: usize = 4;

/// Reassembles `lines.{i}.{field}` form pairs into the embedded array the
/// envelope expects. Rows marked removed, or with every value blank, are
/// dropped — so "remove" and "never filled in" collapse to the same thing.
///
/// The whole array is sent on every save (ADR-008: children are embedded),
/// which is exactly what lets hooks and the Tier-2 line-differ see the full
/// document rather than a patch.
fn collect_rows(
    prefix: &str,
    child: &DocType,
    fields: &[(String, String)],
) -> Vec<serde_json::Value> {
    let mut rows: Vec<serde_json::Value> = Vec::new();
    for i in 0.. {
        let row_prefix = format!("{prefix}.{i}.");
        let present: Vec<&(String, String)> =
            fields.iter().filter(|(k, _)| k.starts_with(&row_prefix)).collect();
        if present.is_empty() {
            break; // no more rendered rows
        }
        let get = |name: &str| -> &str {
            present
                .iter()
                .find(|(k, _)| k == &format!("{row_prefix}{name}"))
                .map(|(_, v)| v.as_str())
                .unwrap_or("")
        };
        if get("__remove") == "on" {
            continue;
        }
        let mut obj = serde_json::Map::new();
        let mut any = false;
        for f in &child.fields {
            let raw = get(&f.fieldname);
            if !raw.trim().is_empty() {
                any = true;
            }
            obj.insert(f.fieldname.clone(), typed_value(f, raw));
        }
        if any {
            rows.push(serde_json::Value::Object(obj));
        }
    }
    rows
}

/// Form value -> the REST typed-value form, per metadata. Money is DECIMAL
/// on the wire (never a float), links are records, checks are bools.
fn typed_value(f: &DocField, raw: &str) -> serde_json::Value {
    let raw = raw.trim();
    match f.fieldtype.as_str() {
        "Currency" => serde_json::json!({ "kind": "decimal", "v": if raw.is_empty() { "0" } else { raw } }),
        "Int" => serde_json::json!({ "kind": "int", "v": raw.parse::<i64>().unwrap_or(0) }),
        "Check" => serde_json::json!({ "kind": "bool", "v": raw == "on" || raw == "true" }),
        "Link" => serde_json::json!({ "kind": "record", "v": raw }),
        _ => serde_json::json!(raw),
    }
}

// ── Layout ──────────────────────────────────────────────────────────────────

#[layout("/")]
async fn root_layout(cx: &Cx, slot: Result) -> Result {
    let sess = session(cx);
    let flash_msg = take_flash(cx);
    view! {
        <!DOCTYPE html>
        <html>
            <head>
                <title>"Frust Desk"</title>
            </head>
            <body style="font-family: system-ui, sans-serif; max-width: 72rem; margin: 1.5rem auto; padding: 0 1rem; color: #1a1a1a;">
                <nav style="display: flex; gap: 1rem; align-items: baseline; border-bottom: 2px solid #eee; padding-bottom: 0.6rem;">
                    <a href="/" style="font-weight: 700; text-decoration: none; color: #1a1a1a;">"Frust Desk"</a>
                    if sess.is_some() {
                        <a href="/reports">"Reports"</a>
                    }
                    <span style="flex: 1;"></span>
                    match &sess {
                        Some(s) => {
                            <span style="color: #666;">(&s.user) " · " (&s.role)</span>
                            <a href="/logout">"log out"</a>
                        }
                        None => {
                            <a href="/login">"log in"</a>
                        }
                    }
                </nav>
                if let Some(m) = &flash_msg {
                    <p style="color: #b00020; background: #fdecea; padding: 8px 12px; border-radius: 4px; margin-top: 0.8rem;">(m)</p>
                }
                (slot?)
            </body>
        </html>
    }
}

// ── Login / logout ──────────────────────────────────────────────────────────

#[page("/login")]
async fn login_page(_cx: &Cx) -> Result {
    view! { login_form(message: None) }
}

#[component]
async fn login_form(message: Option<String>) -> Result {
    view! {
        <h1>"Log in"</h1>
        if let Some(m) = &message {
            <p style="color: #b00020; background: #fdecea; padding: 8px 12px; border-radius: 4px;">(m)</p>
        }
        <form method="post" action="/login-submit" style="max-width: 20rem;">
            <label style="display:block; margin: 8px 0 2px; font-weight: 600;">"User"</label>
            <input type="text" name="user" required="required" style="width: 100%;">
            <label style="display:block; margin: 8px 0 2px; font-weight: 600;">"Password"</label>
            <input type="password" name="pass" required="required" style="width: 100%;">
            <button type="submit" style="margin-top: 12px;">"Log in"</button>
        </form>
    }
}

#[derive(Deserialize)]
struct LoginInput {
    user: String,
    pass: String,
}

#[route(POST "/login-submit")]
async fn login_submit(cx: &Cx, Form(input): Form<LoginInput>) -> Result<SeeOther> {
    let (code, body) = kernel::call(None, "/login", &serde_json::json!({ "user": input.user, "pass": input.pass }));
    if code != 200 {
        flash(cx, "Login failed — check your user and password.");
        return Ok(see_other("/login"));
    }
    let token = body["token"].as_str().unwrap_or_default().to_string();
    let user = body["user"].as_str().unwrap_or_default().to_string();
    let role = body["role"].as_str().unwrap_or_default().to_string();
    let jar = cookies(cx);
    jar.add(Cookie::build(("frust_session", token)).path("/").http_only(true).build());
    jar.add(Cookie::build(("frust_user", user)).path("/").build());
    jar.add(Cookie::build(("frust_role", role)).path("/").build());
    Ok(see_other("/"))
}

#[page("/logout")]
async fn logout(cx: &Cx) -> Result {
    if let Some(s) = session(cx) {
        let _ = kernel::call(Some(&s.token), "/logout", &serde_json::json!({}));
    }
    let jar = cookies(cx);
    for name in ["frust_session", "frust_user", "frust_role"] {
        jar.remove(Cookie::build((name, "")).path("/").build());
    }
    Err(redirect("/login").into())
}

// ── Home: the DocType directory ─────────────────────────────────────────────

#[page("/")]
async fn home(cx: &Cx) -> Result {
    let s = require_session(cx)?;
    let doctypes = meta_list(&s).map_err(err500)?;
    let is_manager = s.role == "manager";
    view! {
        <h1>"DocTypes"</h1>
        <table border="0" cellpadding="6" style="border-collapse: collapse; min-width: 30rem;">
            for dt in &doctypes {
                <tr style="border-bottom: 1px solid #eee;">
                    <td style="font-weight: 600;">(dt.label_or_name())</td>
                    <td>
                        if dt.submittable {
                            <small style="color: #666;">"submittable"</small>
                        }
                    </td>
                    <td><a href=(format!("/list/{}", dt.name))>"list"</a></td>
                    <td><a href=(format!("/form/{}", dt.name))>"new"</a></td>
                    <td>
                        if is_manager {
                            <a href=(format!("/script/{}", dt.name))>
                                if dt.script().is_some() { "script ●" } else { "script" }
                            </a>
                        }
                    </td>
                </tr>
            }
        </table>
        if is_manager {
            <h2 style="margin-top: 2rem;">"Create a DocType"</h2>
            <form method="post" action="/new-doctype">
                <input type="text" name="name" placeholder="doctype name (e.g. purchase_order)" size="30" required="required">
                <label style="margin-left: 8px;">
                    <input type="checkbox" name="submittable"> "submittable"
                </label>
                <button type="submit" style="margin-left: 8px;">"create + sync"</button>
            </form>
            <p><small>"Metadata lands in the kernel, the schema syncs live, and the list/form render on the next request — no restarts."</small></p>
        }
    }
}

#[derive(Deserialize)]
struct NewDoctype {
    name: String,
    #[serde(default)]
    submittable: Option<String>,
}

#[route(POST "/new-doctype")]
async fn new_doctype(cx: &Cx, Form(input): Form<NewDoctype>) -> Result<SeeOther> {
    let Some(s) = session(cx) else { return Ok(see_other("/login")) };
    let name: String =
        input.name.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
    if name.is_empty() {
        flash(cx, "The DocType needs a name.");
        return Ok(see_other("/"));
    }
    let meta = serde_json::json!({
        "name": name,
        "label": name.replace('_', " "),
        "submittable": input.submittable.is_some(),
        "fields": [
            { "fieldname": "title", "label": "Title", "fieldtype": "Data", "required": true },
            { "fieldname": "total", "label": "Total", "fieldtype": "Currency", "required": true },
            { "fieldname": "notes", "label": "Notes", "fieldtype": "Text", "allow_on_submit": true },
        ]
    });
    let (code, body) = kernel::call(Some(&s.token), "/doctype", &serde_json::json!({ "meta": meta }));
    if code != 200 {
        flash(cx, &kernel::friendly(code, &body));
        return Ok(see_other("/"));
    }
    Ok(see_other(&format!("/form/{name}")))
}

#[component]
async fn error_block(message: String, back: String) -> Result {
    view! {
        <h1>"Can't do that"</h1>
        <p style="color: #b00020; background: #fdecea; padding: 10px 14px; border-radius: 4px;">(&message)</p>
        <p><a href=(&back)>"← back"</a></p>
    }
}

// ── List view: Tier-0 shapes only ───────────────────────────────────────────

#[path_param(error = bad_request("bad doctype name"))]
struct DoctypeName(String);

#[derive(Default)]
struct ListQuery {
    month: Option<String>,
    field: Option<String>,
    value: Option<String>,
    sort: Option<String>,
    start: u64,
}

fn list_query(cx: &Cx) -> ListQuery {
    #[query_params(error = redirect("?"))]
    struct Raw {
        month: Option<String>,
        f: Option<String>,
        v: Option<String>,
        sort: Option<String>,
        start: Option<String>,
    }
    let raw = query_params::<Raw>(cx).ok();
    match raw {
        Some(r) => ListQuery {
            month: r.month.clone().filter(|m| !m.is_empty()),
            field: r.f.clone().filter(|f| !f.is_empty()),
            value: r.v.clone().filter(|v| !v.is_empty()),
            sort: r.sort.clone().filter(|s| !s.is_empty()),
            start: r.start.as_deref().and_then(|s| s.parse().ok()).unwrap_or(0),
        },
        None => ListQuery::default(),
    }
}

const PAGE: u64 = 20;

/// WO-012: focus-scoped live updates (ADR-011).
///
/// The subscription is opened by the BROWSER against the kernel, carrying the
/// same session cookie every other request carries — a socket is a session.
/// It is scoped to FOCUS: opened when the list is visible, closed on
/// `pagehide`/`visibilitychange`, so the kernel's parked count tracks focused
/// views rather than open tabs (the writer tax is paid only for views someone
/// is actually looking at).
///
/// A tick carries `{action, id}` only — the client REFETCHES through the
/// normal read door, so the push path never becomes a second data path with
/// its own permission story. Budget refusal (429) is not an error here: the
/// meta-refresh above is already doing the job.
#[component]
async fn live_updates(doctype: &str) -> Result {
    // NOTE: view! escapes text, so this source contains no `<`, `>` or `&` —
    // hence `function ()` rather than arrows, and nested ifs rather than `&&`.
    // (The alternative is an asset bundle the Desk deliberately does without.)
    let script = format!(
        r#"(function () {{
  var TABLE = "{doctype}";
  var sub = null, timer = null, stopped = false;
  var es = null, sseFailed = false;

  // WO-032: SSE is the transport; polling below is the FALLBACK (REQ-6.5.2).
  // Realtime stays an enhancement — if the stream never establishes, or the
  // browser has no EventSource, the page degrades to the old poll and keeps
  // working. `onTick` is shared, so the dirty-guard contract (WO-014) is
  // identical on both paths.
  function onTick() {{
    if (window.__frustOnTick) window.__frustOnTick(); else location.reload();
  }}
  function openSse() {{
    if (stopped) return;
    if (typeof EventSource === "undefined") {{ sseFailed = true; open(); return; }}
    var opened = false;
    es = new EventSource("/live/sse/" + TABLE);
    es.addEventListener("tick", function () {{ opened = true; onTick(); }});
    es.addEventListener("idle", function () {{ opened = true; }});
    es.onopen = function () {{ opened = true; }};
    es.onerror = function () {{
      // EventSource retries on its own; only a stream that NEVER opened is
      // treated as unavailable (budget refusal, realtime off, no proxy support)
      if (opened) return;
      closeSse();
      if (!sseFailed) {{ sseFailed = true; open(); }}
    }};
  }}
  function closeSse() {{
    if (es) {{ es.close(); es = null; }}
  }}
  function open() {{
    if (sub) return;
    if (stopped) return;
    fetch("/live/subscribe/" + TABLE, {{ method: "POST" }}).then(function (r) {{
      if (!r.ok) return null;                  // 429 budget: polling covers it
      return r.json();
    }}).then(function (b) {{
      if (!b) return;
      sub = b.sub;
      timer = setInterval(poll, 3000);
    }}).catch(function () {{}});
  }}
  function poll() {{
    if (!sub) return;
    fetch("/live/events/" + sub, {{ method: "POST" }}).then(function (r) {{
      if (!r.ok) {{ close(); return null; }}
      return r.json();
    }}).then(function (b) {{
      if (!b) return;
      if (!b.alive) {{ close(); return; }}     // reconnect = refetch (ADR-011)
      // the dirty guard decides what a tick means (WO-014 criterion 5):
      // never stomp in-progress edits; a clean page still refreshes at once
      if (b.events) {{ if (b.events.length) {{ onTick(); }} }}
    }}).catch(function () {{ close(); }});
  }}
  function close() {{
    if (timer) {{ clearInterval(timer); timer = null; }}
    if (sub) {{ navigator.sendBeacon("/live/unsubscribe/" + sub); sub = null; }}
  }}
  function start() {{ if (sseFailed) open(); else openSse(); }}
  function stop() {{ closeSse(); close(); }}
  // blur stops the stream (the WO-012 writer-tax rule: pay only for views
  // someone is looking at); focus resumes on whichever transport is live
  document.addEventListener("visibilitychange", function () {{
    if (document.hidden) stop(); else start();
  }});
  window.addEventListener("pagehide", function () {{ stopped = true; stop(); }});
  if (!document.hidden) start();
}})();"#,
        doctype = doctype
    );
    view! {
        <script>(script)</script>
    }
}

/// The Tier-0 discipline (ADR-010, WO-007 rule table): period filters are
/// EQUALITY on the stored month field — this UI cannot express a raw date
/// range. Entity filters are equality on Select/Link fields.
#[page("/list/{doctype_name}")]
async fn list_page(cx: &Cx) -> Result {
    let s = require_session(cx)?;
    let name = path_param::<DoctypeName>(cx)?.to_string();
    let dt = meta_one(&s, &name).map_err(err500)?;
    let q = list_query(cx);

    // build the contract filter from Tier-0 shapes only
    let mut clauses = Vec::new();
    let has_month = dt.fields.iter().any(|f| f.fieldname == "month");
    if let (true, Some(m)) = (has_month, &q.month) {
        clauses.push(serde_json::json!({ "path": "month", "op": "eq", "value": m }));
    }
    if let (Some(f), Some(v)) = (&q.field, &q.value) {
        if let Some(field) = dt.fields.iter().find(|df| &df.fieldname == f) {
            let val = typed_value(field, v);
            clauses.push(serde_json::json!({ "path": f, "op": "eq", "value": val }));
        }
    }
    let filter = match clauses.len() {
        0 => serde_json::Value::Null,
        1 => clauses[0].clone(),
        _ => serde_json::json!({ "and": clauses }),
    };
    let (sort_field, sort_dir) = match &q.sort {
        Some(spec) => match spec.split_once(':') {
            Some((f, d)) => (f.to_string(), d.to_string()),
            None => (spec.clone(), "asc".into()),
        },
        None => ("id".to_string(), "asc".to_string()),
    };
    let body = serde_json::json!({
        "filter": filter,
        "order": { "path": sort_field, "dir": sort_dir },
        "limit": PAGE,
        "start": q.start,
    });
    let (code, out) = kernel::call(Some(&s.token), &format!("/read/{name}"), &body);
    if code == 401 {
        return Err(redirect("/login").into());
    }
    if code != 200 {
        return view! { error_block(message: kernel::friendly(code, &out), back: "/".to_string()) };
    }
    let rows = out["rows"].as_array().cloned().unwrap_or_default();

    let cols: Vec<String> = dt.fields.iter().map(|f| f.fieldname.clone()).collect();
    let base_qs = |start: u64| -> String {
        let mut parts = vec![format!("start={start}")];
        if let Some(m) = &q.month { parts.push(format!("month={m}")); }
        if let (Some(f), Some(v)) = (&q.field, &q.value) { parts.push(format!("f={f}&v={v}")); }
        if let Some(so) = &q.sort { parts.push(format!("sort={so}")); }
        format!("?{}", parts.join("&"))
    };
    let months = recent_months();
    let is_manager = s.role == "manager";

    view! {
        // REQ-6.5.2: polling is the BASE, never removed — a 60 s meta-refresh
        // works with JS off, over a dead socket, past a budget refusal.
        // Realtime (below) only makes it feel instant when it is available.
        <meta http-equiv="refresh" content="60">
        live_updates(doctype: &name)
        <h1>(dt.label_or_name()) " — " (rows.len()) " row(s)"</h1>
        <form method="get" style="display: flex; gap: 0.6rem; align-items: baseline; margin: 0.6rem 0; flex-wrap: wrap;">
            if has_month {
                <label>"Month: "
                    <select name="month">
                        <option value="">"(all)"</option>
                        for m in &months {
                            if Some(m) == q.month.as_ref() {
                                <option selected="selected">(m)</option>
                            } else {
                                <option>(m)</option>
                            }
                        }
                    </select>
                </label>
            }
            <label>"Filter: "
                <select name="f">
                    <option value="">"(field)"</option>
                    for f in dt.fields.iter().filter(|f| matches!(f.fieldtype.as_str(), "Select" | "Link" | "Data")) {
                        if Some(&f.fieldname) == q.field.as_ref() {
                            <option value=(&f.fieldname) selected="selected">(f.label_or_name())</option>
                        } else {
                            <option value=(&f.fieldname)>(f.label_or_name())</option>
                        }
                    }
                </select>
                " = "
                <input type="text" name="v" size="14" value=(q.value.clone().unwrap_or_default())>
            </label>
            <button type="submit">"Apply"</button>
            <a href="?">"clear"</a>
        </form>
        <table border="1" cellpadding="6" style="border-collapse: collapse; width: 100%;">
            <tr style="background: #f7f7f7;">
                <th><a href=(format!("/list/{name}{}", base_qs(0)).replace("start=0", "start=0&sort=id:asc"))>"id"</a></th>
                <th>"status"</th>
                if dt.submittable {
                    <th>"docstatus"</th>
                }
                for c in &cols {
                    <th><a href=(format!("/list/{name}?sort={c}:asc"))>(c)</a></th>
                }
            </tr>
            for row in &rows {
                <tr>
                    <td>
                        <a href=(format!(
                            "/doc/{name}/{}",
                            row["id"].as_str().unwrap_or("?").split_once(':').map(|p| p.1).unwrap_or("?")
                        ))>
                            (row["id"].as_str().unwrap_or("?").to_string())
                        </a>
                    </td>
                    <td>(row["status"].as_str().unwrap_or("").to_string())</td>
                    if dt.submittable {
                        <td>(docstatus_badge(row["docstatus"].as_i64().unwrap_or(0)))</td>
                    }
                    for c in &cols {
                        <td>(cell(&row[c]))</td>
                    }
                </tr>
            }
        </table>
        <p>
            if q.start >= PAGE {
                <a href=(format!("/list/{name}{}", base_qs(q.start - PAGE)))>"← prev"</a>
            }
            " "
            if rows.len() as u64 == PAGE {
                <a href=(format!("/list/{name}{}", base_qs(q.start + PAGE)))>"next →"</a>
            }
        </p>
        <p>
            <a href=(format!("/form/{name}"))>"+ new " (dt.label_or_name())</a>
            if is_manager {
                " · " <small style="color:#666;">"click a row for its audit trail"</small>
            }
        </p>
    }
}

fn cell(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::Null => String::new(),
        serde_json::Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn docstatus_badge(ds: i64) -> String {
    match ds {
        0 => "Draft".into(),
        1 => "Submitted".into(),
        2 => "Cancelled".into(),
        n => format!("? ({n})"),
    }
}

/// The month picker's options: last 18 months. Tier-0 by construction —
/// the UI offers equality buckets, never a range control.
fn recent_months() -> Vec<String> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let days = now / 86400;
    // civil date from days since epoch (Howard Hinnant's algorithm, ints only)
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let mut y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let mut m = mp + 3;
    if m > 12 {
        y += 1;
        m -= 12;
    }
    let mut out = Vec::new();
    for _ in 0..18 {
        out.push(format!("{y:04}-{m:02}"));
        m -= 1;
        if m == 0 {
            m = 12;
            y -= 1;
        }
    }
    out
}

// ── Form: new record ────────────────────────────────────────────────────────

/// WO-014: the dynamic form. Every field gets its own VALUE signal, created
/// in a loop from runtime metadata (the dynamic-signals pattern), and the
/// declarative rules compile into expressions over those signals.
///
/// What that buys: `depends_on`, `read_only_when`, `required_when` and
/// `invalid_when` evaluate in the browser with ZERO round-trips. Only
/// `fetch_from` costs one, because only it needs the server.
///
/// Operators are selected at RENDER time (a `match` per rule) because `$()`
/// expressions are macro-expanded at compile time — the rule's operator is
/// data, so each arm carries its own compiled expression. That is the whole
/// trick behind "no recompile for a new rule on a new DocType".
#[page("/form/{doctype_name}")]
async fn form_page(cx: &Cx) -> Result {
    let s = require_session(cx)?;
    let name = path_param::<DoctypeName>(cx)?.to_string();
    let dt = meta_one(&s, &name).map_err(err500)?;

    // one value signal per metadata field — created at run time, from data
    let values: Vec<Signal<String>> =
        dt.fields.iter().map(|_| Signal::new(String::new())).collect();
    let index_of = |fieldname: &str| dt.fields.iter().position(|f| f.fieldname == fieldname);

    view! {
        <script type="module" src="/runtime.js"></script>
        <h1>"New " (dt.label_or_name())</h1>
        <p style="color:#666; font-size:0.9rem;">
            "Fields react to each other in the browser — no round-trips except "
            <code>"fetch_from"</code> "."
        </p>

        // declare every field signal to the browser runtime
        for sig in &values { (SignalDeclaration::new(sig)) }

        // WO-017: the lazy-load gate, and the whole of it. A scriptless
        // DocType emits nothing here, so the form costs exactly the document
        // plus the runtime — the engine is not merely deferred, it is absent.
        if dt.script().is_some() {
            <div id="script-status" style="display:none; padding:6px 10px; border-radius:4px; margin:6px 0;"></div>
            <script type="module" src=(format!("/engine-boot/{}", dt.name))></script>
        }

        <form id="doc-form" method="post" action=(format!("/submit/{}", dt.name))>
            for i in 0..dt.fields.len() {
                let field = &dt.fields[i];
                let val = &values[i];
                // depends_on: the source field's signal drives visibility
                let dep = field.depends_on.as_ref().and_then(|r| index_of(&r.field).map(|j| (r, &values[j])));
                let ro = field.read_only_when.as_ref().and_then(|r| index_of(&r.field).map(|j| (r, &values[j])));
                let req = field.required_when.as_ref().and_then(|r| index_of(&r.field).map(|j| (r, &values[j])));
                let bad = field.invalid_when.as_ref().and_then(|r| index_of(&r.field).map(|j| (r, &values[j])));

                match dep {
                    Some((rule, src)) => {
                        let t = rule.target();
                        match rule.op.as_str() {
                            "ne" => {
                                <div :hidden=$(src.get() == t) style="margin:10px 0;">
                                    dyn_field(field: field, val: val, ro: ro, req: req, bad: bad)
                                </div>
                            }
                            "not_empty" => {
                                <div :hidden=$(src.get().is_empty()) style="margin:10px 0;">
                                    dyn_field(field: field, val: val, ro: ro, req: req, bad: bad)
                                </div>
                            }
                            "empty" => {
                                <div :hidden=$(!src.get().is_empty()) style="margin:10px 0;">
                                    dyn_field(field: field, val: val, ro: ro, req: req, bad: bad)
                                </div>
                            }
                            // default: eq
                            _ => {
                                <div :hidden=$(src.get() != t) style="margin:10px 0;">
                                    dyn_field(field: field, val: val, ro: ro, req: req, bad: bad)
                                </div>
                            }
                        }
                    }
                    None => {
                        <div style="margin:10px 0;">
                            dyn_field(field: field, val: val, ro: ro, req: req, bad: bad)
                        </div>
                    }
                }
            }
            <button type="submit" style="margin-top: 10px;">"Save draft"</button>
        </form>
    }
}

/// One dynamic field: label (with a reactive required marker), the input
/// bound to its signal, and a reactive validation message.
#[component]
async fn dyn_field<'a>(
    field: &'a DocField,
    val: &'a Signal<String>,
    ro: Option<(&'a Rule, &'a Signal<String>)>,
    req: Option<(&'a Rule, &'a Signal<String>)>,
    bad: Option<(&'a Rule, &'a Signal<String>)>,
) -> Result {
    view! {
        <label style="display:block; font-weight:600;">
            (field.label_or_name())
            if field.required {
                <span style="color:#b00020;">" *"</span>
            }
            // required_when: the marker itself is reactive
            match req {
                Some((rule, src)) => {
                    let t = rule.target();
                    if rule.op == "ne" {
                        <span style="color:#b00020;" :hidden=$(src.get() == t)>" *"</span>
                    } else {
                        <span style="color:#b00020;" :hidden=$(src.get() != t)>" *"</span>
                    }
                }
                None => {}
            }
        </label>

        // read_only_when: :disabled tracks the rule
        match ro {
            Some((rule, src)) => {
                let t = rule.target();
                // `read_only_when: f eq v` disables while the source EQUALS v
                if rule.op == "ne" {
                    field_input(field: field, val: val, disabled_when_eq: None, disabled_when_ne: Some((src, t)))
                } else {
                    field_input(field: field, val: val, disabled_when_eq: Some((src, t)), disabled_when_ne: None)
                }
            }
            None => {
                field_input(field: field, val: val, disabled_when_eq: None, disabled_when_ne: None)
            }
        }

        // invalid_when: client-side validation message, zero round-trips.
        // Money comparisons go through the Decimal surrogate — exact, and
        // structurally incapable of computing a stored value.
        match bad {
            Some((rule, src)) => {
                let t = rule.target();
                let msg = rule.text();
                // the comparison target is parsed ONCE, server-side, and
                // captured — the browser only compares, never computes
                let limit = Decimal::parse_or_zero(&t);
                match rule.op.as_str() {
                    "gt" => <span style="color:#b00020; font-size:0.85rem;"
                        :hidden=$(!(src.get().to_decimal_or_zero() > limit))>(msg)</span>,
                    "lt" => <span style="color:#b00020; font-size:0.85rem;"
                        :hidden=$(!(src.get().to_decimal_or_zero() < limit))>(msg)</span>,
                    "ge" => <span style="color:#b00020; font-size:0.85rem;"
                        :hidden=$(!(src.get().to_decimal_or_zero() >= limit))>(msg)</span>,
                    "empty" => <span style="color:#b00020; font-size:0.85rem;"
                        :hidden=$(!src.get().is_empty())>(msg)</span>,
                    _ => <span style="color:#b00020; font-size:0.85rem;"
                        :hidden=$(src.get() != t)>(msg)</span>,
                }
            }
            None => {}
        }
    }
}

#[component]
async fn field_input<'a>(
    field: &'a DocField,
    val: &'a Signal<String>,
    disabled_when_eq: Option<(&'a Signal<String>, String)>,
    disabled_when_ne: Option<(&'a Signal<String>, String)>,
) -> Result {
    view! {
        if field.fieldtype == "Select" {
            match (disabled_when_eq, disabled_when_ne) {
                (Some((src, t)), _) => {
                    <select name=(&field.fieldname) :disabled=$(src.get() == t)
                        @change=$(|e: topcoat::runtime::Event| val.set(e.target.value))>
                        for opt in &field.options { <option>(opt)</option> }
                    </select>
                }
                (_, Some((src, t))) => {
                    <select name=(&field.fieldname) :disabled=$(src.get() != t)
                        @change=$(|e: topcoat::runtime::Event| val.set(e.target.value))>
                        for opt in &field.options { <option>(opt)</option> }
                    </select>
                }
                _ => {
                    <select name=(&field.fieldname)
                        @change=$(|e: topcoat::runtime::Event| val.set(e.target.value))>
                        for opt in &field.options { <option>(opt)</option> }
                    </select>
                }
            }
        } else if field.fieldtype == "Text" {
            <textarea name=(&field.fieldname) rows="3" cols="48"
                @input=$(|e: topcoat::runtime::Event| val.set(e.target.value))></textarea>
        } else {
            // Currency renders as text + inputmode: decimal in, decimal out
            match (disabled_when_eq, disabled_when_ne) {
                (Some((src, t)), _) => {
                    <input type="text" name=(&field.fieldname) size="40" :disabled=$(src.get() == t)
                        @input=$(|e: topcoat::runtime::Event| val.set(e.target.value))>
                }
                (_, Some((src, t))) => {
                    <input type="text" name=(&field.fieldname) size="40" :disabled=$(src.get() != t)
                        @input=$(|e: topcoat::runtime::Event| val.set(e.target.value))>
                }
                _ => {
                    <input type="text" name=(&field.fieldname) size="40"
                        @input=$(|e: topcoat::runtime::Event| val.set(e.target.value))>
                }
            }
        }
    }
}

/// WO-015 criterion 6: the per-line diff, computed presentation-side.
///
/// ADR-008 A4 recorded that embedded children make the changefeed store
/// whole-document entries, and promised the per-line view as a *computation*
/// over before/after rather than a storage change. This is that computation,
/// minimally: pair rows by index, report added / removed / changed fields.
///
/// A feed entry is either `{update: <doc>}` (create) or `{current: <after>,
/// update: [json-patch undo ops]}`; for the changed case the "before" lines
/// are reconstructed from the patch ops that target `/lines`.
fn line_diffs(entry: &serde_json::Value) -> Vec<String> {
    let mut out = Vec::new();
    let empty = Vec::new();
    for ch in entry.get("changes").and_then(|c| c.as_array()).unwrap_or(&empty) {
        let Some(after) = ch.get("current").or_else(|| ch.get("update")).filter(|v| v.is_object())
        else {
            continue;
        };
        let after_lines = after.get("lines").and_then(|l| l.as_array()).cloned().unwrap_or_default();

        // undo-patch ops rebuild the previous rows for a changed document
        let mut before_lines = after_lines.clone();
        let mut touched = false;
        if let Some(ops) = ch.get("update").and_then(|u| u.as_array()) {
            for op in ops {
                let Some(path) = op.get("path").and_then(|p| p.as_str()) else { continue };
                if !path.starts_with("/lines") {
                    continue;
                }
                touched = true;
                let parts: Vec<&str> = path.trim_start_matches('/').split('/').collect();
                match (op.get("op").and_then(|o| o.as_str()), parts.as_slice()) {
                    (Some("add"), ["lines", i]) => {
                        if let (Ok(i), Some(v)) = (i.parse::<usize>(), op.get("value")) {
                            if i <= before_lines.len() {
                                before_lines.insert(i, v.clone());
                            }
                        }
                    }
                    (Some("remove"), ["lines", i]) => {
                        if let Ok(i) = i.parse::<usize>() {
                            if i < before_lines.len() {
                                before_lines.remove(i);
                            }
                        }
                    }
                    (Some("replace"), ["lines", i, field]) => {
                        if let (Ok(i), Some(v)) = (i.parse::<usize>(), op.get("value")) {
                            if let Some(row) = before_lines.get_mut(i) {
                                row[*field] = v.clone();
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        if !touched && ch.get("current").is_some() {
            continue; // an update that did not touch lines
        }

        let label = |row: &serde_json::Value| -> String {
            row.get("item").and_then(|i| i.as_str()).unwrap_or("(row)").to_string()
        };
        let n = before_lines.len().max(after_lines.len());
        for i in 0..n {
            match (before_lines.get(i), after_lines.get(i)) {
                (None, Some(a)) => out.push(format!("+ added   {}", label(a))),
                (Some(b), None) => out.push(format!("- removed {}", label(b))),
                (Some(b), Some(a)) if b != a => {
                    let fields = a.as_object().map(|o| o.keys().cloned().collect::<Vec<_>>()).unwrap_or_default();
                    for f in fields {
                        if b.get(&f) != a.get(&f) {
                            out.push(format!(
                                "~ {} · {}: {} -> {}",
                                label(a),
                                f,
                                cell(&b[&f]),
                                cell(&a[&f])
                            ));
                        }
                    }
                }
                _ => {}
            }
        }
    }
    out
}

/// WO-015: the child-table line editor.
///
/// Rows render from the CHILD DocType's own metadata (Tier-1: a child type
/// created at runtime gets an editor with no recompile). Existing rows plus
/// `SPARE_ROWS` blanks are rendered up front, each with its own signals; the
/// "Add row" button reveals the next blank by bumping one counter signal, so
/// adding a row costs no DOM creation and no round-trip.
///
/// Deliberately NOT a grid: no per-cell reactivity, no bulk edit, no ranges.
/// That boundary is ADR-004 revisit-trigger #1 and it stays armed.
#[component]
async fn line_editor<'a>(
    parent_field: &'a str,
    child: &'a DocType,
    rows: &'a [serde_json::Value],
    shown: &'a Signal<f64>,
    editable: bool,
    row_money: &'a [Signal<String>],
) -> Result {
    let existing = rows.len();
    let total_rows = existing + if editable { SPARE_ROWS } else { 0 };
    view! {
        <fieldset style="border:1px solid #ddd; border-radius:4px; padding:10px; margin:12px 0;">
            <legend style="font-weight:600;">(child.label_or_name()) " lines"</legend>
            <table style="width:100%; border-collapse:collapse;">
                <tr style="background:#f7f7f7;">
                    for cf in &child.fields {
                        <th style="text-align:left; padding:4px 6px; font-size:0.85rem;">(cf.label_or_name())</th>
                    }
                    if editable {
                        <th style="width:4rem; font-size:0.85rem;">"remove"</th>
                    }
                </tr>
                for i in 0..total_rows {
                    let idx = i as f64;
                    let existing_row = rows.get(i);
                    // rows beyond the existing ones stay hidden until revealed
                    let always = i < existing;
                    if always {
                        <tr>
                            line_cells(prefix: parent_field, i: i, child: child, row: existing_row,
                                       editable: editable, money: row_money.get(i))
                        </tr>
                    } else {
                        <tr :hidden=$(!(shown.get() > idx))>
                            line_cells(prefix: parent_field, i: i, child: child, row: existing_row,
                                       editable: editable, money: row_money.get(i))
                        </tr>
                    }
                }
            </table>
            if editable {
                <button type="button" style="margin-top:8px;"
                    @click=$(|_e| shown.set(shown.get() + 1.0))>"+ Add row"</button>
            }
        </fieldset>
    }
}

#[component]
async fn line_cells<'a>(
    prefix: &'a str,
    i: usize,
    child: &'a DocType,
    row: Option<&'a serde_json::Value>,
    editable: bool,
    money: Option<&'a Signal<String>>,
) -> Result {
    view! {
        for cf in &child.fields {
            let name = format!("{prefix}.{i}.{}", cf.fieldname);
            let value = row.map(|r| cell(&r[&cf.fieldname])).unwrap_or_default();
            <td style="padding:3px 6px;">
                if !editable {
                    // criterion 5: at Submitted rows freeze with the form
                    if value.is_empty() { <i style="color:#999;">"—"</i> } else { (&value) }
                } else if cf.fieldtype == "Currency" {
                    // criterion 4: decimals in/out; comparisons only — the
                    // line total is the server's job (see the total row)
                    match money {
                        Some(sig) => {
                            <input type="text" inputmode="decimal" name=(&name) value=(&value) size="10"
                                @input=$(|e: topcoat::runtime::Event| sig.set(e.target.value))>
                        }
                        None => {
                            <input type="text" inputmode="decimal" name=(&name) value=(&value) size="10">
                        }
                    }
                } else if cf.fieldtype == "Select" {
                    <select name=(&name)>
                        for opt in &cf.options {
                            if opt == &value { <option selected="selected">(opt)</option> }
                            else { <option>(opt)</option> }
                        }
                    </select>
                } else {
                    <input type="text" name=(&name) value=(&value) size="14">
                }
            </td>
        }
        if editable {
            <td style="text-align:center;">
                <input type="checkbox" name=(format!("{prefix}.{i}.__remove"))>
            </td>
        }
    }
}

/// WO-014 criterion 5: the dirty-field guard.
///
/// **Reconciliation rule:** a live tick may never discard un-saved input.
/// While the form is dirty, the realtime reload is suppressed and the tick
/// becomes a visible "changed elsewhere" banner; the user resolves it by
/// saving (their write wins, and the lattice/hooks still judge it) or by
/// reloading deliberately (they discard their own edits, knowingly). A clean
/// form still refreshes instantly, so the common case keeps its liveness.
#[component]
async fn dirty_guard() -> Result {
    // Delegated from `document`, so this does not depend on the form
    // existing yet (the guard renders above it).
    let script = r##"(function () {
  window.__frustDirty = false;
  document.addEventListener("input", function (e) {
    if (!e.target.closest) return;
    if (!e.target.closest("#doc-form")) return;
    window.__frustDirty = true;
    var b = document.getElementById("dirty-note");
    if (b) b.style.display = "block";
  });
  window.__frustOnTick = function () {
    if (!window.__frustDirty) { location.reload(); return; }
    var s = document.getElementById("stale-note");
    if (s) s.style.display = "block";
  };
})();"##;
    view! {
        <div id="dirty-note" style="display:none; color:#856404; background:#fff3cd; padding:6px 10px; border-radius:4px; margin:6px 0;">
            "Unsaved changes — live refresh is paused while you type."
        </div>
        <div id="stale-note" style="display:none; color:#721c24; background:#f8d7da; padding:6px 10px; border-radius:4px; margin:6px 0;">
            "This document changed elsewhere. Save to keep your edits, or reload to see theirs."
        </div>
        <script>(script)</script>
    }
}

/// Serves the vendored runtime script. Embedded at build time, so the Desk
/// stays a single binary with no asset bundle (WO-009 posture) while still
/// getting real signals.
#[route(GET "/runtime.js")]
async fn runtime_js() -> Result<Js<&'static str>> {
    Ok(Js(include_str!(
        "../../topcoat/crates/topcoat-runtime/browser/dist/index.js"
    )))
}

// ── WO-017: the Tier-2 script engine, served lazily ─────────────────────────
//
// The engine is the SAME `script_engine.wasm` the kernel runs under wasmtime,
// put through `jco transpile` — one artifact, two hosts (ADR-007). Assets are
// embedded in the binary (the WO-009 no-asset-bundle posture holds); "lazy"
// is a statement about REQUESTS, not about binary size. Nothing below is
// fetched unless a DocType actually carries a script.

#[path_param(error = bad_request("bad engine file"))]
struct EngineFile(String);

/// Serves one engine asset. The transpiler emits Node-shaped specifiers, so
/// they are rewritten to sibling URLs on the way out — this keeps the served
/// tree flat and, more importantly, means the page needs no import map (an
/// import map would have to survive `view!`'s HTML escaping, which is a trap
/// we already paid for once in WO-014).
#[route(GET "/engine/{engine_file}")]
async fn engine_asset(cx: &Cx) -> Result<Response> {
    let file = path_param::<EngineFile>(cx)?.to_string();
    if file == "script_engine.core.wasm" {
        return Wasm(include_bytes!("../assets/engine/script_engine.core.wasm").as_slice())
            .into_response(cx);
    }
    let js: String = match file.as_str() {
        "script_engine.js" => include_str!("../assets/engine/script_engine.js")
            .replace("'../host-api.js'", "'./host-api.js'")
            .replace("'@bytecodealliance/preview2-shim/cli'", "'./cli.js'")
            .replace("'@bytecodealliance/preview2-shim/clocks'", "'./clocks.js'")
            .replace("'@bytecodealliance/preview2-shim/io'", "'./io.js'")
            .replace("'@bytecodealliance/preview2-shim/random'", "'./random.js'"),
        "worker.js" => include_str!("../assets/engine/worker.js").into(),
        "host-api.js" => include_str!("../assets/engine/host-api.js").into(),
        "cli.js" => include_str!("../assets/engine/cli.js").into(),
        "clocks.js" => include_str!("../assets/engine/clocks.js").into(),
        "io.js" => include_str!("../assets/engine/io.js").into(),
        "random.js" => include_str!("../assets/engine/random.js").into(),
        "config.js" => include_str!("../assets/engine/config.js").into(),
        "environment.js" => include_str!("../assets/engine/environment.js").into(),
        _ => return Err(bad_request("no such engine file").into()),
    };
    Js(js).into_response(cx)
}

/// The per-DocType boot module: the loader plus that DocType's script, in one
/// request. Generated rather than static because the script text has to reach
/// the engine somehow, and embedding it in the page would put user-authored
/// JS through `view!`'s escaper.
///
/// `_setEnv` is the seam the engine already reads (`FRUST_SCRIPT`), so the
/// browser host feeds the script exactly the way the kernel host does.
#[route(GET "/engine-boot/{doctype_name}")]
async fn engine_boot(cx: &Cx) -> Result<Js<String>> {
    let s = require_session(cx)?;
    let name = path_param::<DoctypeName>(cx)?.to_string();
    let dt = meta_one(&s, &name).map_err(err500)?;
    let Some(script) = dt.script() else {
        // No script: hand back an inert module rather than an error, so a
        // race against a just-edited DocType degrades to "does nothing".
        return Ok(Js("export {};".to_string()));
    };

    // fieldname -> WIT variant tag, so the doc crosses the boundary typed.
    // Currency is `decimal-v`: money stays a string on both sides (REQ-6.2.1).
    let kinds: serde_json::Map<String, serde_json::Value> = dt
        .fields
        .iter()
        .map(|f| {
            let tag = match f.fieldtype.as_str() {
                "Currency" => "decimal-v",
                "Int" => "int-v",
                "Check" => "bool-v",
                _ => "text-v",
            };
            (f.fieldname.clone(), serde_json::json!(tag))
        })
        .collect();

    // `to_string` on a JSON string yields a safe JS literal, which is why the
    // script never needs escaping by hand.
    let script_lit = serde_json::json!(script).to_string();
    let kinds_lit = serde_json::Value::Object(kinds).to_string();
    Ok(Js(format!(
        "{}\nconst SCRIPT = {script_lit};\nconst KINDS = {kinds_lit};\nboot(SCRIPT, KINDS);\n",
        include_str!("../assets/engine/boot.js")
    )))
}

// ── WO-017 item 4: client-script authoring (manager tier) ───────────────────
//
// The Frappe client-script UX with real isolation underneath: attach a script
// to a DocType through the UI, and the NEXT form load runs it — through the
// same lazy-load gate (item 1), under the same watchdog (item 2), behind the
// same decimal catch (item 3). The Desk renders role-appropriately, but the
// KERNEL's require_manager on the script endpoint is the enforcement; hiding
// the page is courtesy, not security (WO-008 posture).

#[page("/script/{doctype_name}")]
async fn script_page(cx: &Cx) -> Result {
    let s = require_session(cx)?;
    let name = path_param::<DoctypeName>(cx)?.to_string();
    let dt = meta_one(&s, &name).map_err(err500)?;
    let current = dt.script().unwrap_or_default().to_string();
    let has_script = !current.is_empty();
    #[query_params(error = redirect("?"))]
    struct ScriptQuery {
        saved: Option<String>,
    }
    let saved = query_params::<ScriptQuery>(cx).ok().is_some_and(|q| q.saved.is_some());

    view! {
        <h1>"Client script — " (dt.label_or_name())</h1>
        if saved {
            <p style="color:#155724; background:#d4edda; padding:6px 10px; border-radius:4px;">
                "Saved. The next form load runs this version — nothing restarts."
            </p>
        }
        <p style="color:#666; max-width: 46rem;">
            "Runs in the form, sandboxed: no network, no DOM, no page access. "
            "It sees one object, " <code>"doc"</code> ", holding the form's fields. "
            "Mutate " <code>"doc"</code> " to change fields; " <code>"throw"</code>
            " to reject with a message. A script that loops or allocates is "
            "killed and the form keeps working."
        </p>
        <form method="post" action=(format!("/script-save/{}", dt.name))>
            <textarea name="script" rows="16" cols="90" spellcheck="false"
                style="font-family: ui-monospace, monospace; font-size: 0.9rem; width: 100%; max-width: 52rem;"
                placeholder="// e.g.\n// if (doc.status === &quot;Draft&quot; && Number(doc.total) > 10000) {\n//   doc.status = &quot;Needs Approval&quot;;\n// }">(&current)</textarea>
            <div style="margin-top: 8px; display: flex; gap: 0.8rem; align-items: baseline;">
                <button type="submit">"Save script"</button>
                if has_script {
                    <button type="submit" name="clear" value="1"
                        style="color:#b00020;">"Remove script"</button>
                }
                <a href=(format!("/form/{}", dt.name))>"open the form"</a>
                <a href="/">"back"</a>
            </div>
        </form>
        <h2 style="margin-top: 2rem; font-size: 1rem;">"Money in scripts"</h2>
        <p style="color:#666; max-width: 46rem;">
            "Currency fields arrive as exact decimal " <b>"strings"</b> " and must leave the same way. "
            "Bare arithmetic on one (" <code>"doc.total + 1"</code> ") concatenates or produces a float, "
            "and a float on a Currency field is " <b>"rejected, not stored"</b> ". The safe path:"
        </p>
        <pre style="background:#f6f6f6; padding: 10px 12px; border-radius: 4px; max-width: 46rem; overflow-x: auto;"><code>"var v = Number(doc.amount) * 3;   // compute
doc.amount = v.toFixed(2);        // round explicitly, write back a string"</code></pre>
        <p style="color:#666; max-width: 46rem;">
            <small>"Exact money arithmetic belongs on the server; a client script should route, flag and label money, not compute it."</small>
        </p>
    }
}

#[route(POST "/script-save/{doctype_name}")]
async fn script_save(cx: &Cx, Form(fields): Form<Vec<(String, String)>>) -> Result<SeeOther> {
    let Some(s) = session(cx) else { return Ok(see_other("/login")) };
    let name = path_param::<DoctypeName>(cx)?.to_string();
    let clear = fields.iter().any(|(k, _)| k == "clear");
    let script = if clear {
        String::new()
    } else {
        fields.iter().find(|(k, _)| k == "script").map(|(_, v)| v.clone()).unwrap_or_default()
    };
    let (code, out) = kernel::call(
        Some(&s.token),
        &format!("/doctype/{name}/script"),
        &serde_json::json!({ "script": script }),
    );
    if code != 200 {
        flash(cx, &kernel::friendly(code, &out));
        return Ok(see_other(&format!("/script/{name}")));
    }
    Ok(see_other(&format!("/script/{name}?saved=1")))
}

#[component]
async fn field_row(field: &DocField, value: String, editable: bool) -> Result {
    view! {
        <div style="margin: 10px 0;">
            <label style="display: block; font-weight: 600;">
                (field.label_or_name())
                if field.required {
                    <span style="color: #b00020;">" *"</span>
                }
            </label>
            if !editable {
                <div style="padding: 4px 0; color: #444;">
                    if value.is_empty() { <i style="color:#999;">"—"</i> } else { (&value) }
                </div>
            } else if field.fieldtype == "Select" {
                <select name=(&field.fieldname)>
                    for opt in &field.options {
                        if opt == &value {
                            <option selected="selected">(opt)</option>
                        } else {
                            <option>(opt)</option>
                        }
                    }
                </select>
            } else if field.fieldtype == "Text" {
                <textarea name=(&field.fieldname) rows="3" cols="48">(&value)</textarea>
            } else if field.fieldtype == "Currency" {
                // decimal in, decimal out — money never becomes a float
                <input type="text" inputmode="decimal" name=(&field.fieldname) value=(&value) placeholder="0.00">
            } else if field.fieldtype == "Check" {
                if value == "true" {
                    <input type="checkbox" name=(&field.fieldname) checked="checked">
                } else {
                    <input type="checkbox" name=(&field.fieldname)>
                }
            } else {
                <input type="text" name=(&field.fieldname) value=(&value) size="40">
            }
        </div>
    }
}

#[route(POST "/submit/{doctype_name}")]
async fn submit_new(cx: &Cx, Form(fields): Form<Vec<(String, String)>>) -> Result<SeeOther> {
    let Some(s) = session(cx) else { return Ok(see_other("/login")) };
    let name = path_param::<DoctypeName>(cx)?.to_string();
    let Ok(dt) = meta_one(&s, &name) else {
        flash(cx, "That DocType does not exist.");
        return Ok(see_other("/"));
    };

    let mut doc = serde_json::Map::new();
    for f in &dt.fields {
        let raw = fields.iter().find(|(k, _)| k == &f.fieldname).map(|(_, v)| v.as_str()).unwrap_or("");
        doc.insert(f.fieldname.clone(), typed_value(f, raw));
    }
    let (code, body) = kernel::call(
        Some(&s.token),
        &format!("/write/{name}"),
        &serde_json::json!({ "doc": doc }),
    );
    if code == 401 {
        return Ok(see_other("/login"));
    }
    if code != 200 {
        flash(cx, &kernel::friendly(code, &body));
        return Ok(see_other(&format!("/form/{name}")));
    }
    let id = body["created"]["id"].as_str().unwrap_or("?");
    let key = id.split_once(':').map(|p| p.1).unwrap_or("?");
    Ok(see_other(&format!("/doc/{name}/{key}")))
}

// ── Record view: the docstatus lifecycle as affordances ─────────────────────

#[path_param(error = bad_request("bad record key"))]
struct RecordKey(String);

#[page("/doc/{doctype_name}/{record_key}")]
async fn doc_page(cx: &Cx) -> Result {
    let s = require_session(cx)?;
    let name = path_param::<DoctypeName>(cx)?.to_string();
    let key = path_param::<RecordKey>(cx)?.to_string();
    let dt = meta_one(&s, &name).map_err(err500)?;

    let body = serde_json::json!({
        "filter": { "path": "id", "op": "eq", "value": { "kind": "record", "v": format!("{name}:{key}") } }
    });
    let (code, out) = kernel::call(Some(&s.token), &format!("/read/{name}"), &body);
    if code == 401 {
        return Err(redirect("/login").into());
    }
    if code != 200 {
        return view! { error_block(message: kernel::friendly(code, &out), back: format!("/list/{name}")) };
    }
    let Some(row) = out["rows"].as_array().and_then(|a| a.first()).cloned() else {
        return view! { error_block(
            message: "No such record — or it isn't yours to see.".to_string(),
            back: format!("/list/{name}"),
        ) };
    };

    let ds = row["docstatus"].as_i64().unwrap_or(0);
    // the lifecycle as affordances; the lattice EVENT is the floor beneath
    let (ds_state, editable_all, editable_allowed, ds_can_submit, can_cancel) = if !dt.submittable {
        ("".to_string(), true, true, false, false)
    } else {
        match ds {
            0 => ("Draft".to_string(), true, true, true, false),
            1 => ("Submitted".to_string(), false, true, false, true),
            _ => ("Cancelled".to_string(), false, false, false, false),
        }
    };
    let is_manager = s.role == "manager";

    // ── WO-031: workflow transition buttons ──
    // Ask the kernel what THIS user's role may do from THIS document's state.
    // The kernel computes it from `available(state, role)` — the same data its
    // judge uses — so a button that renders is a transition that will be
    // allowed. No workflow → `workflow: null`, and the raw docstatus
    // affordances below stand unchanged (criterion 1).
    let (wf_code, wf_out) = kernel::call(Some(&s.token), &format!("/workflow/{name}/{key}"), &serde_json::json!({}));
    let under_workflow = wf_code == 200 && wf_out["workflow"].is_string();
    let wf_state = wf_out["state"].as_str().unwrap_or("").to_string();
    let wf_actions: Vec<String> = wf_out["actions"]
        .as_array()
        .map(|a| a.iter().filter_map(|t| t["action"].as_str().map(String::from)).collect())
        .unwrap_or_default();
    // Under a workflow the transition buttons are the ONLY lifecycle
    // affordance: the raw docstatus submit/cancel bypass the judge, so they
    // are suppressed and the workflow drives docstatus through `/transition`.
    let can_submit = ds_can_submit && !under_workflow;
    let can_cancel = can_cancel && !under_workflow;
    // The badge shows the workflow state when there is one, else the docstatus.
    let state = if under_workflow { wf_state.clone() } else { ds_state };

    // ── WO-015: child tables ──
    // Each Table field names its child DocType in `options`; the child's own
    // metadata drives the row columns, so a child type created at runtime
    // gets a working editor with no recompile.
    let mut child_meta: Vec<(String, DocType)> = Vec::new();
    let mut row_arrays: Vec<(String, Vec<serde_json::Value>)> = Vec::new();
    for f in dt.fields.iter().filter(|f| f.fieldtype == "Table") {
        if let Some(child_name) = f.options.first() {
            if let Ok(child) = meta_one(&s, child_name) {
                child_meta.push((f.fieldname.clone(), child));
            }
        }
        let rows = row[&f.fieldname].as_array().cloned().unwrap_or_default();
        row_arrays.push((f.fieldname.clone(), rows));
    }
    // one reveal counter per table, and one money signal per rendered row
    // (row-scoped, so WO-014 rules can apply per line — criterion 3)
    let table_shown: Vec<Signal<f64>> =
        child_meta.iter().map(|_| Signal::new(0.0)).collect();
    let max_rows = row_arrays.iter().map(|(_, r)| r.len()).max().unwrap_or(0) + SPARE_ROWS;
    let line_money: Vec<Signal<String>> =
        (0..max_rows).map(|_| Signal::new(String::new())).collect();

    view! {
        <h1>
            (dt.label_or_name()) " " (&key)
            if dt.submittable {
                <span style=(format!(
                    "margin-left: 0.8rem; font-size: 0.9rem; padding: 2px 10px; border-radius: 10px; background: {};",
                    match ds { 0 => "#fff3cd", 1 => "#d4edda", _ => "#f8d7da" }
                ))>(state)</span>
            }
        </h1>
        if ds == 2 {
            <p style="color: #721c24; background: #f8d7da; padding: 8px 12px; border-radius: 4px;">
                "This document is cancelled. It is permanently read-only."
            </p>
        }
        // WO-014 criterion 5 — the reconciliation rule, stated:
        // a realtime tick NEVER overwrites a form the user is editing. The
        // page marks itself dirty on first input; the live script's reload
        // is suppressed while dirty, and the tick surfaces as a banner the
        // user dismisses by saving or reloading. Staleness is visible;
        // typing is never stomped (the classic Frappe annoyance, ruled).
        dirty_guard()
        <script type="module" src="/runtime.js"></script>
        // one reveal-counter signal per child table (WO-015)
        for sig in &table_shown { (SignalDeclaration::new(sig)) }
        for sig in &line_money { (SignalDeclaration::new(sig)) }
        <form id="doc-form" method="post" action=(format!("/save/{name}/{key}"))>
            for field in &dt.fields {
                if field.fieldtype == "Table" {
                    match child_meta.iter().find(|(fname, _)| fname == &field.fieldname) {
                        Some((_, child)) => {
                            let rows = row_arrays
                                .iter()
                                .find(|(fname, _)| fname == &field.fieldname)
                                .map(|(_, r)| r.as_slice())
                                .unwrap_or(&[]);
                            let shown = &table_shown[0];
                            line_editor(
                                parent_field: &field.fieldname,
                                child: child,
                                rows: rows,
                                shown: shown,
                                editable: editable_all,
                                row_money: &line_money,
                            )
                            // criterion 4, stated honestly in the UI: the
                            // total is computed by the server's hooks on
                            // save — never faked client-side
                            <p style="margin:4px 0 12px; color:#444;">
                                <b>"Total: "</b>
                                (cell(&row["total"]))
                                <small style="color:#888;">" (computed on save)"</small>
                            </p>
                        }
                        None => {}
                    }
                } else {
                    field_row(
                        field: field,
                        // criterion 3: the LATTICE still governs. A field shown
                        // by depends_on is still frozen at Submitted unless it
                        // is allow_on_submit — dynamism composes with the floor,
                        // it does not outrank it.
                        value: cell(&row[&field.fieldname]),
                        editable: editable_all || (editable_allowed && field.allow_on_submit),
                    )
                }
            }
            if editable_all || (editable_allowed && dt.fields.iter().any(|f| f.allow_on_submit)) {
                <button type="submit" name="action" value="save" style="margin-top: 10px;">"Save"</button>
            }
            if can_submit {
                <button type="submit" name="action" value="submit" style="margin-left: 8px; font-weight: 700;">"Submit"</button>
            }
            if can_cancel {
                <button type="submit" name="action" value="cancel" style="margin-left: 8px; color: #b00020;">"Cancel document"</button>
            }
        </form>
        // WO-031: the workflow's transition buttons, in their own form so a
        // transition carries ONLY the action (the kernel judges on action +
        // current state, never on edited fields — approving is not saving).
        // These are the sole lifecycle affordance under a workflow; the raw
        // docstatus submit/cancel are suppressed above.
        if under_workflow && !wf_actions.is_empty() {
            <form method="post" action=(format!("/transition/{name}/{key}")) style="margin-top: 14px;">
                <span style="color:#555; margin-right:8px;">"Workflow — " (&wf_state) ":"</span>
                for act in &wf_actions {
                    <button type="submit" name="action" value=(act.as_str()) style="margin-right: 8px; font-weight: 700;">(act.as_str())</button>
                }
            </form>
        }
        <p style="margin-top: 1.2rem;">
            <a href=(format!("/list/{name}"))>"← list"</a>
            if is_manager {
                " · " <a href=(format!("/audit/{name}/{key}"))>"audit trail"</a>
            }
        </p>
    }
}

#[route(POST "/save/{doctype_name}/{record_key}")]
async fn save_doc(cx: &Cx, Form(fields): Form<Vec<(String, String)>>) -> Result<SeeOther> {
    let Some(s) = session(cx) else { return Ok(see_other("/login")) };
    let name = path_param::<DoctypeName>(cx)?.to_string();
    let key = path_param::<RecordKey>(cx)?.to_string();
    let Ok(dt) = meta_one(&s, &name) else {
        flash(cx, "That DocType does not exist.");
        return Ok(see_other("/"));
    };
    let action = fields
        .iter()
        .find(|(k, _)| k == "action")
        .map(|(_, v)| v.as_str())
        .unwrap_or("save");

    let mut doc = serde_json::Map::new();
    match action {
        // lifecycle transitions carry ONLY docstatus — the lattice EVENT
        // under the write is the enforcement, this is just the affordance
        "submit" => {
            doc.insert("docstatus".into(), serde_json::json!({ "kind": "int", "v": 1 }));
        }
        "cancel" => {
            doc.insert("docstatus".into(), serde_json::json!({ "kind": "int", "v": 2 }));
        }
        _ => {
            for f in &dt.fields {
                // WO-015: a child table submits as the WHOLE embedded array,
                // so hooks and the Tier-2 line-differ see the full document
                // rather than a patch (ADR-008: children are embedded).
                if f.fieldtype == "Table" {
                    let Some(child_name) = f.options.first() else { continue };
                    let Ok(child) = meta_one(&s, child_name) else { continue };
                    let rows = collect_rows(&f.fieldname, &child, &fields);
                    doc.insert(f.fieldname.clone(), serde_json::Value::Array(rows));
                } else if let Some((_, raw)) = fields.iter().find(|(k, _)| k == &f.fieldname) {
                    doc.insert(f.fieldname.clone(), typed_value(f, raw));
                }
            }
        }
    }
    let (code, body) = kernel::call(
        Some(&s.token),
        &format!("/write/{name}"),
        &serde_json::json!({ "doc": doc, "record": key }),
    );
    if code == 401 {
        return Ok(see_other("/login"));
    }
    if code != 200 {
        flash(cx, &kernel::friendly(code, &body));
    }
    Ok(see_other(&format!("/doc/{name}/{key}")))
}

/// WO-031: drive a workflow transition. A UI affordance over the proven
/// `/transition` endpoint (WO-018) — the button carries an action, the kernel
/// judges it and the lattice EVENT backstops. The Desk reimplements no
/// transition logic; it posts the action and surfaces the typed refusal.
#[route(POST "/transition/{doctype_name}/{record_key}")]
async fn transition_doc(cx: &Cx, Form(fields): Form<Vec<(String, String)>>) -> Result<SeeOther> {
    let Some(s) = session(cx) else { return Ok(see_other("/login")) };
    let name = path_param::<DoctypeName>(cx)?.to_string();
    let key = path_param::<RecordKey>(cx)?.to_string();
    let Some((_, action)) = fields.iter().find(|(k, _)| k == "action") else {
        flash(cx, "No workflow action was given.");
        return Ok(see_other(&format!("/doc/{name}/{key}")));
    };
    let (code, body) = kernel::call(
        Some(&s.token),
        &format!("/transition/{name}/{key}"),
        &serde_json::json!({ "action": action }),
    );
    if code == 401 {
        return Ok(see_other("/login"));
    }
    if code != 200 {
        // criterion 3: the typed E_WORKFLOW/E_DOCSTATUS refusal, as prose
        flash(cx, &kernel::friendly(code, &body));
    }
    Ok(see_other(&format!("/doc/{name}/{key}")))
}

// ── Live updates: session-scoped proxy to the kernel (WO-012) ───────────────
// The browser never holds a kernel token. These routes attach the session's
// bearer server-side, so a live subscription is exactly as authenticated as
// every other call — a socket is a session (kernel owns sessions, 🚫 bucket).

#[path_param(error = bad_request("bad name"))]
struct LiveName(String);

#[route(POST "/live/subscribe/{live_name}")]
async fn live_subscribe(cx: &Cx) -> Result<String> {
    let s = require_session(cx)?;
    let table = path_param::<LiveName>(cx)?.to_string();
    let (code, body) = kernel::call(Some(&s.token), &format!("/subscribe/{table}"), &serde_json::json!({}));
    if code != 200 {
        // budget refusal / disabled realtime: the list keeps polling
        return Err(topcoat::router::error::bad_request("live unavailable").into());
    }
    Ok(body.to_string())
}

#[route(POST "/live/events/{live_name}")]
async fn live_events(cx: &Cx) -> Result<String> {
    let s = require_session(cx)?;
    let sub = path_param::<LiveName>(cx)?.to_string();
    let (code, body) = kernel::call(Some(&s.token), &format!("/events/{sub}"), &serde_json::json!({}));
    if code != 200 {
        return Err(topcoat::router::error::bad_request("subscription gone").into());
    }
    Ok(body.to_string())
}

/// WO-032: the push transport — one long-lived SSE stream per focused view,
/// replacing the browser's 3 s poll.
///
/// **Why this does not pin a thread per subscriber (criterion 2).** The
/// kernel's `/events/{sub}` is a NON-BLOCKING drain — it locks, empties a Vec
/// and returns (`realtime.rs::drain`), so there is no long-poll to hold open.
/// The stream therefore sleeps with `tokio::time::sleep` (which releases the
/// worker) and only occupies a thread for the ~1 ms drain call itself. A
/// `std::thread::sleep` here — the naive shape — would pin one OS thread for
/// the whole subscription and cap the Desk at core-count viewers.
///
/// **Honest bound:** SSE removes *browser* polling, not Desk→kernel polling.
/// The kernel realtime API is drain-based, so the Desk still polls it on the
/// user's behalf; eliminating that needs a streaming kernel endpoint, which is
/// a kernel change and out of this WO's boundary (reported, not built).
///
/// Ticks carry `{action, id}` only (ADR-011) — the browser refetches through
/// the read door, so the push path never becomes a second data path with its
/// own permission story. The subscription runs under the SUBSCRIBER'S session,
/// so a clerk's stream carries only a clerk's events.
#[route(GET "/live/sse/{live_name}")]
async fn live_sse(cx: &Cx) -> Result<Sse<impl Stream<Item = Result<Event>> + use<>>> {
    let s = require_session(cx)?;
    let table = path_param::<LiveName>(cx)?.to_string();
    let (code, body) = kernel::call(Some(&s.token), &format!("/subscribe/{table}"), &serde_json::json!({}));
    if code != 200 {
        // budget refusal (429) / realtime disabled: refuse the stream so the
        // client falls back to polling (REQ-6.5.2) rather than holding a
        // connection that will never tick.
        return Err(topcoat::router::error::bad_request("live unavailable").into());
    }
    let sub = body["sub"].as_str().unwrap_or_default().to_string();

    // The guard unsubscribes when the stream is dropped (browser closed the
    // connection), keeping the WO-012 per-table budget honest instead of
    // waiting out the kernel's 30 s idle reaper.
    let guard = SubGuard { token: s.token.clone(), sub: sub.clone() };

    let events = futures_util::stream::unfold(Some(guard), move |guard| {
        let sub = sub.clone();
        async move {
            let guard = guard?;
            // ASYNC sleep: the worker thread is released between drains.
            #[cfg(not(feature = "naive-blocking-sse"))]
            tokio::time::sleep(std::time::Duration::from_millis(LIVE_DRAIN_MS)).await;
            // WO-032 CONTROL (never shipped): the naive shape. Blocks the tokio
            // worker for the subscription's lifetime — build with
            // `--features naive-blocking-sse` to reproduce the stall this
            // design avoids. Exists so the measurement can be shown to FAIL.
            #[cfg(feature = "naive-blocking-sse")]
            std::thread::sleep(std::time::Duration::from_millis(LIVE_DRAIN_MS));
            let (code, body) =
                kernel::call(Some(&guard.token), &format!("/events/{sub}"), &serde_json::json!({}));
            if code != 200 || !body["alive"].as_bool().unwrap_or(false) {
                return None; // ends the stream; the guard drops and unsubscribes
            }
            let n = body["events"].as_array().map_or(0, |a| a.len());
            // One event per tick BATCH, not per row: the client's response is
            // "refetch", so N ticks and one tick mean the same thing.
            let ev = Event::new().event(if n > 0 { "tick" } else { "idle" }).data(n.to_string());
            Some((Ok(ev), Some(guard)))
        }
    });

    Ok(Sse::new(events).keep_alive(KeepAlive::new()))
}

/// How often the Desk drains the kernel on a subscriber's behalf. Matches the
/// old browser poll interval's responsiveness without the browser round trip.
const LIVE_DRAIN_MS: u64 = 1000;

/// Unsubscribes on drop, so a closed browser connection returns its slot to the
/// per-table budget immediately.
struct SubGuard {
    token: String,
    sub: String,
}

impl Drop for SubGuard {
    fn drop(&mut self) {
        // One short call; the kernel's idle reaper is the backstop if it fails.
        let _ = kernel::call(Some(&self.token), &format!("/unsubscribe/{}", self.sub), &serde_json::json!({}));
    }
}

#[route(POST "/live/unsubscribe/{live_name}")]
async fn live_unsubscribe(cx: &Cx) -> Result<String> {
    let s = require_session(cx)?;
    let sub = path_param::<LiveName>(cx)?.to_string();
    let _ = kernel::call(Some(&s.token), &format!("/unsubscribe/{sub}"), &serde_json::json!({}));
    Ok(r#"{"ok":true}"#.to_string())
}

// ── Reports: rollup-backed, staleness visible ───────────────────────────────

#[page("/reports")]
async fn reports_index(cx: &Cx) -> Result {
    let s = require_session(cx)?;
    let doctypes = meta_list(&s).map_err(err500)?;
    let mut entries: Vec<(String, String, String)> = Vec::new(); // (rollup, tier, source)
    for dt in &doctypes {
        for a in &dt.aggregates {
            let tier = if a.kind == "counter" { "Tier 1 · exact" } else { "Tier 2 · eventually consistent" };
            entries.push((a.rollup.clone(), tier.to_string(), dt.name.clone()));
        }
    }
    view! {
        <h1>"Reports"</h1>
        if entries.is_empty() {
            <p style="color:#666;">"No aggregates are declared yet. Declare one on a DocType's metadata and it appears here."</p>
        }
        <table border="0" cellpadding="6" style="border-collapse: collapse;">
            for (rollup, tier, source) in &entries {
                <tr style="border-bottom: 1px solid #eee;">
                    <td><a href=(format!("/report/{rollup}"))><b>(rollup.replace('_', " "))</b></a></td>
                    <td><small style="color:#666;">(tier)</small></td>
                    <td><small style="color:#666;">"from " (source)</small></td>
                </tr>
            }
        </table>
    }
}

#[path_param(error = bad_request("bad rollup name"))]
struct RollupName(String);

#[page("/report/{rollup_name}")]
async fn report_page(cx: &Cx) -> Result {
    let s = require_session(cx)?;
    let rollup = path_param::<RollupName>(cx)?.to_string();
    let doctypes = meta_list(&s).map_err(err500)?;
    let agg = doctypes
        .iter()
        .flat_map(|dt| dt.aggregates.iter().map(move |a| (dt, a)))
        .find(|(_, a)| a.rollup == rollup);
    let Some((source_dt, agg)) = agg else {
        return view! { error_block(message: "No such report.".to_string(), back: "/reports".to_string()) };
    };
    let is_tier2 = agg.kind == "worker";
    let metric_names: Vec<String> = agg.metrics.iter().map(|m| m.name.clone()).collect();

    // the rollup is a DocType: read through the same contract as any record
    let body = serde_json::json!({ "order": { "path": "k", "dir": "asc" }, "limit": 200 });
    let (code, out) = kernel::call(Some(&s.token), &format!("/read/{rollup}"), &body);
    if code == 401 {
        return Err(redirect("/login").into());
    }
    if code != 200 {
        return view! { error_block(message: kernel::friendly(code, &out), back: "/reports".to_string()) };
    }
    let rows = out["rows"].as_array().cloned().unwrap_or_default();

    // Tier-2: staleness is data, shown, never hidden (ADR-010)
    let lag = if is_tier2 {
        let (lc, lb) = kernel::call(Some(&s.token), &format!("/lag/{rollup}"), &serde_json::json!({}));
        if lc == 200 { Some(lb) } else { None }
    } else {
        None
    };

    view! {
        <meta http-equiv="refresh" content="60">
        <h1>(rollup.replace('_', " "))</h1>
        <p style="color:#666;">
            if is_tier2 {
                "Tier-2 rollup (worker-maintained, eventually consistent) from "
            } else {
                "Tier-1 rollup (transaction-exact) from "
            }
            <b>(&source_dt.name)</b>
        </p>
        if let Some(l) = &lag {
            <p style=(format!(
                "padding: 6px 12px; border-radius: 4px; background: {};",
                if l["pending"].as_u64().unwrap_or(0) == 0 { "#d4edda" } else { "#fff3cd" }
            ))>
                "Staleness: " <b>(l["pending"].as_u64().unwrap_or(0))</b> " pending change(s)"
                if let Some(at) = l["cursor"]["updated_at"].as_str() {
                    " · cursor advanced " (at)
                }
            </p>
        }
        <table border="1" cellpadding="6" style="border-collapse: collapse; min-width: 32rem;">
            <tr style="background:#f7f7f7;">
                <th>"bucket"</th>
                <th>"count"</th>
                for m in &metric_names {
                    <th>(m)</th>
                }
                if metric_names.is_empty() {
                    <th>"qty"</th>
                    <th>"amount"</th>
                }
            </tr>
            for row in &rows {
                <tr>
                    <td>(row["k"].as_str().unwrap_or("?").to_string())</td>
                    <td style="text-align: right;">(cell(&row["n"]))</td>
                    for m in &metric_names {
                        <td style="text-align: right;">(cell(&row[m]))</td>
                    }
                    if metric_names.is_empty() {
                        <td style="text-align: right;">(cell(&row["qty"]))</td>
                        <td style="text-align: right;">(cell(&row["amount"]))</td>
                    }
                </tr>
            }
        </table>
    }
}

// ── Audit trail (manager surface) ───────────────────────────────────────────

#[page("/audit/{doctype_name}/{record_key}")]
async fn audit_page(cx: &Cx) -> Result {
    let s = require_session(cx)?;
    let name = path_param::<DoctypeName>(cx)?.to_string();
    let key = path_param::<RecordKey>(cx)?.to_string();
    let (code, out) = kernel::call(Some(&s.token), &format!("/audit/{name}/{key}"), &serde_json::json!({}));
    if code == 401 {
        return Err(redirect("/login").into());
    }
    if code != 200 {
        return view! { error_block(message: kernel::friendly(code, &out), back: format!("/doc/{name}/{key}")) };
    }
    let entries = out["entries"].as_array().cloned().unwrap_or_default();
    view! {
        <h1>"Audit trail — " (&name) ":" (&key)</h1>
        <p><small style="color:#666;">
            "Storage-layer history from the table changefeed (REQ-3.2.1) — "
            (entries.len()) " of " (out["total"].as_u64().unwrap_or(0)) " feed entries touch this record."
        </small></p>
        // WO-015 criterion 6 — ADR-008 A4's promissory note, cashed.
        // The changefeed stores WHOLE-DOCUMENT entries, so a per-line diff
        // is a PRESENTATION-layer computation over the before/after arrays.
        // Here it is: the audit UI stops owing that answer.
        for entry in &entries {
            let diffs = line_diffs(entry);
            if !diffs.is_empty() {
                <div style="background:#eef7ee; border-left:3px solid #4a4; padding:6px 10px; margin:6px 0;">
                    <b style="font-size:0.85rem;">"Line changes"</b>
                    for d in &diffs {
                        <div style="font-size:0.85rem; font-family:monospace;">(d)</div>
                    }
                </div>
            }
            <pre style="background: #f4f4f4; padding: 8px; overflow-x: auto; border-radius: 4px;">(
                serde_json::to_string_pretty(entry).unwrap_or_default()
            )</pre>
        }
        <p><a href=(format!("/doc/{name}/{key}"))>"← back to the document"</a></p>
    }
}
