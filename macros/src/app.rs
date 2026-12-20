//! `app!` — Flutter-style application declaration.
//!
//! One declarative block carries the startup settings, local
//! build state and the `home` screen:
//!
//! ```ignore
//! pub fn app() -> impl Application {
//!     app! {
//!         title: "My App",
//!         theme: dark,
//!         let count = ctx.signal(&ctx.local_key("count"), || 0u32);
//!         home: Scaffold {
//!             title: "My App"
//!             Column {
//!                 spacing: 16
//!                 padding: 24
//!                 Text(format!("Clicks: {}", ctx.observe(&count))) { size: 24 }
//!                 Button("Increment") {
//!                     on_click: move || count.update(|n| *n += 1)
//!                 }
//!             }
//!         }
//!     }
//! }
//! ```
//!
//! Expansion is sugar over the public `Home` adapter:
//! `Home::new(move |ctx: &mut BuildContext| { <let statements>;
//! ui!(ctx; <home>) })` with `.title(...)` and the theme
//! setting applied. No second runtime, state store or
//! lifecycle: everything still runs through `Application`.
//!
//! Header entries:
//! - `title: <expr>` — window title (`Home::title`).
//! - `theme: light | dark | system` — appearance mode
//!   (`Home::theme_mode`, resolved by the runtime). Any other
//!   expression calls `Home::theme(<expr>)`.
//! - `services: <expr>` — app-scoped service registration
//!   (`Home::services`): a closure `|registry| ...` or a
//!   function such as `bindings::register`. Runs once before
//!   the first build; pages resolve with `ctx.service::<T>()`.
//! - `let <binding>;` — local declarations evaluated on every
//!   build with the active `ctx` (`ctx.signal`, `ctx.theme`,
//!   `ctx.observe`, ...).
//! - `home: <component>` — the root view, compiled with the
//!   canonical `ui!(ctx; ...)` grammar. It consumes the rest
//!   of the block (a trailing comma is allowed).

use proc_macro::{Delimiter, Group, Ident, Punct, Spacing, Span, TokenStream, TokenTree};

use crate::parser::Diag;

fn err(message: impl Into<String>, span: Span) -> Diag {
    Diag {
        message: message.into(),
        span,
    }
}

fn ident_str(tt: &TokenTree) -> Option<String> {
    match tt {
        TokenTree::Ident(id) => Some(id.to_string()),
        _ => None,
    }
}

fn is_single_colon(tt: &TokenTree) -> bool {
    matches!(
        tt,
        TokenTree::Punct(p) if p.as_char() == ':' && p.spacing() == Spacing::Alone
    )
}

fn ident_str_at(trees: &[TokenTree], at: usize) -> Option<String> {
    trees.get(at).and_then(ident_str)
}

/// `name:` at the top level of the app declaration.
fn prop_at(trees: &[TokenTree], at: usize, name: &str) -> bool {
    ident_str_at(trees, at).as_deref() == Some(name)
        && trees.get(at + 1).is_some_and(is_single_colon)
}

fn span_at(trees: &[TokenTree], at: usize) -> Span {
    trees
        .get(at)
        .map(TokenTree::span)
        .unwrap_or_else(Span::call_site)
}

fn is_punct_at(trees: &[TokenTree], at: usize, ch: char) -> bool {
    matches!(trees.get(at), Some(TokenTree::Punct(p)) if p.as_char() == ch)
}

fn is_header_start(trees: &[TokenTree], at: usize) -> bool {
    prop_at(trees, at, "title")
        || prop_at(trees, at, "theme")
        || prop_at(trees, at, "services")
        || prop_at(trees, at, "home")
        || ident_str_at(trees, at).as_deref() == Some("let")
}

/// Collects one property value until a top-level comma, a
/// statement semicolon, or the next header entry.
fn collect_value(
    trees: &[TokenTree],
    at: &mut usize,
    prop: &str,
) -> Result<TokenStream, Diag> {
    let start = *at;
    let mut out: Vec<TokenTree> = Vec::new();
    while *at < trees.len() {
        let tt = &trees[*at];
        if is_punct_at(trees, *at, ',') || is_punct_at(trees, *at, ';') {
            break;
        }
        if !out.is_empty() && is_header_start(trees, *at) {
            break;
        }
        out.push(tt.clone());
        *at += 1;
    }
    if out.is_empty() {
        return Err(err(
            format!("expected a value after `{prop}:`"),
            span_at(trees, start),
        ));
    }
    if is_punct_at(trees, *at, ',') {
        *at += 1;
    }
    Ok(out.into_iter().collect())
}

enum ThemeValue {
    Mode(&'static str),
    Expr(TokenStream),
}

struct ParsedApp {
    title: Option<TokenStream>,
    theme: Option<ThemeValue>,
    services: Option<TokenStream>,
    prelude: TokenStream,
    home: TokenStream,
}

fn parse_app(input: TokenStream) -> Result<ParsedApp, Diag> {
    let trees: Vec<TokenTree> = input.into_iter().collect();
    if trees.is_empty() {
        return Err(err(
            "app! requires a `home:` component",
            Span::call_site(),
        ));
    }
    let mut at = 0usize;
    let mut title: Option<TokenStream> = None;
    let mut title_seen: Option<Span> = None;
    let mut theme: Option<ThemeValue> = None;
    let mut theme_seen: Option<Span> = None;
    let mut services: Option<TokenStream> = None;
    let mut services_seen: Option<Span> = None;
    let mut prelude: Vec<TokenTree> = Vec::new();
    let mut home: Option<TokenStream> = None;

    while at < trees.len() {
        if prop_at(&trees, at, "home") {
            let name_span = span_at(&trees, at);
            at += 2;
            let mut root: Vec<TokenTree> = trees[at.min(trees.len())..].to_vec();
            if root
                .last()
                .is_some_and(|tt| matches!(tt, TokenTree::Punct(p) if p.as_char() == ','))
            {
                root.pop();
            }
            if root.is_empty() {
                return Err(err("`home:` requires a root component", name_span));
            }
            home = Some(root.into_iter().collect());
            break;
        }
        if prop_at(&trees, at, "title") {
            let name_span = span_at(&trees, at);
            if let Some(first) = title_seen {
                return Err(err("duplicate `title:` in app!", first));
            }
            title_seen = Some(name_span);
            at += 2;
            title = Some(collect_value(&trees, &mut at, "title")?);
            continue;
        }
        if prop_at(&trees, at, "theme") {
            let name_span = span_at(&trees, at);
            if let Some(first) = theme_seen {
                return Err(err("duplicate `theme:` in app!", first));
            }
            theme_seen = Some(name_span);
            at += 2;
            let value = collect_value(&trees, &mut at, "theme")?;
            let words: Vec<TokenTree> = value.clone().into_iter().collect();
            theme = Some(match words.as_slice() {
                [TokenTree::Ident(id)] => match id.to_string().as_str() {
                    "light" => ThemeValue::Mode("Light"),
                    "dark" => ThemeValue::Mode("Dark"),
                    "system" => ThemeValue::Mode("System"),
                    _ => ThemeValue::Expr(value),
                },
                _ => ThemeValue::Expr(value),
            });
            continue;
        }
        if prop_at(&trees, at, "services") {
            let name_span = span_at(&trees, at);
            if let Some(first) = services_seen {
                return Err(err("duplicate `services:` in app!", first));
            }
            services_seen = Some(name_span);
            at += 2;
            services = Some(collect_value(&trees, &mut at, "services")?);
            continue;
        }
        if ident_str_at(&trees, at).as_deref() == Some("let") {
            let start = at;
            let mut found = false;
            while at < trees.len() {
                let tt = &trees[at];
                at += 1;
                if matches!(tt, TokenTree::Punct(p) if p.as_char() == ';') {
                    found = true;
                    break;
                }
            }
            if !found {
                return Err(err(
                    "`let` declaration must end with `;`",
                    span_at(&trees, start),
                ));
            }
            prelude.extend(trees[start..at].iter().cloned());
            continue;
        }
        return Err(err(
            "unexpected token in app!; expected `title:`, `theme:`, `services:`, `let` state or `home:`",
            span_at(&trees, at),
        ));
    }

    let Some(home) = home else {
        return Err(err(
            "app! requires a `home:` component",
            span_at(&trees, trees.len().saturating_sub(1)),
        ));
    };
    Ok(ParsedApp {
        title,
        theme,
        services,
        prelude: prelude.into_iter().collect(),
        home,
    })
}

pub fn expand_app(input: TokenStream) -> Result<TokenStream, Vec<Diag>> {
    let parsed = parse_app(input).map_err(|d| vec![d])?;

    // Compile `home:` with the canonical `ui!(ctx; ...)`
    // grammar and expander: app! adds only the surrounding
    // adapter. The generated closure parameter uses the call
    // site span so `ctx` in the user's `let` declarations
    // resolves to it.
    let ctx = Ident::new("ctx", Span::call_site());
    let mut ui_input: Vec<TokenTree> = Vec::new();
    ui_input.push(TokenTree::Ident(ctx));
    let mut semi = Punct::new(';', Spacing::Alone);
    semi.set_span(Span::call_site());
    ui_input.push(TokenTree::Punct(semi));
    ui_input.extend(parsed.home);
    let expanded_ui = crate::expand::expand_ui(ui_input.into_iter().collect())?;

    let mut body = TokenStream::new();
    body.extend(parsed.prelude);
    body.extend(expanded_ui);

    let closure = parse_static("move |ctx: &mut ::kairux::BuildContext| -> ::kairux::View");
    let mut closure_parts: Vec<TokenTree> = closure.into_iter().collect();
    closure_parts.push(group(Delimiter::Brace, body));

    let mut out = parse_static("::kairux::Home::new");
    out.extend(std::iter::once(group(
        Delimiter::Parenthesis,
        closure_parts.into_iter().collect(),
    )));

    if let Some(title) = parsed.title {
        out.extend(parse_static(".title"));
        out.extend(std::iter::once(group(Delimiter::Parenthesis, title)));
    }
    if let Some(theme) = parsed.theme {
        match theme {
            ThemeValue::Mode(mode) => {
                out.extend(parse_static(&format!(
                    ".theme_mode(::kairux::material::ThemeMode::{mode})"
                )));
            }
            ThemeValue::Expr(expr) => {
                out.extend(parse_static(".theme"));
                out.extend(std::iter::once(group(Delimiter::Parenthesis, expr)));
            }
        }
    }
    if let Some(services) = parsed.services {
        out.extend(parse_static(".services"));
        out.extend(std::iter::once(group(Delimiter::Parenthesis, services)));
    }
    Ok(out)
}

fn parse_static(source: &str) -> TokenStream {
    source
        .parse::<TokenStream>()
        .expect("static app! expansion tokens")
}

fn group(delimiter: Delimiter, inner: TokenStream) -> TokenTree {
    let mut group = Group::new(delimiter, inner);
    group.set_span(Span::call_site());
    TokenTree::Group(group)
}
