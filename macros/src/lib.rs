//! `ui!`/`app!` — the declarative UI and application
//! compilers for Kairux (Phase M02). Std-only procedural
//! macro crate: hand-written tokenizer/parser over
//! `proc_macro` token trees, no syn/quote/proc-macro2
//! dependencies.
//!
//! Grammar, contracts and limitations:
//! `docs/modernization/declarative-ui-spec.md`.
//!
//! ```ignore
//! ui! {
//!     Scaffold {
//!         title: "Welcome"
//!         Column {
//!             spacing: 12,
//!             padding: 16,
//!             Text("Hello") { size: 28 }
//!             Button("Start") { on_click: START }
//!         }
//!     }
//! }
//! ```

mod app;
mod ast;
mod expand;
mod parser;
mod registry;

use proc_macro::{Delimiter, Ident, Literal, Punct, Spacing, TokenStream};

/// Renders collected diagnostics as one `compile_error!`
/// carrying every message joined by newlines.
fn compile_errors(errors: Vec<parser::Diag>) -> TokenStream {
    let joined = errors
        .iter()
        .map(|d| d.message.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    let span = errors
        .first()
        .map(|d| d.span)
        .unwrap_or_else(proc_macro::Span::call_site);
    let mut bang = Punct::new('!', Spacing::Alone);
    bang.set_span(span);
    let mut lit = Literal::string(&joined);
    lit.set_span(span);
    let mut out: Vec<proc_macro::TokenTree> = vec![
        proc_macro::TokenTree::Ident(Ident::new("compile_error", span)),
        proc_macro::TokenTree::Punct(bang),
    ];
    let mut g = proc_macro::Group::new(Delimiter::Parenthesis, {
        let mut s = TokenStream::new();
        s.extend(std::iter::once(proc_macro::TokenTree::Literal(lit)));
        s
    });
    g.set_span(span);
    out.push(proc_macro::TokenTree::Group(g));
    out.into_iter().collect()
}

#[proc_macro]
pub fn ui(input: TokenStream) -> TokenStream {
    match expand::expand_ui(input) {
        Ok(ts) => ts,
        // One `compile_error!` carrying every diagnostic
        // (joined): several in expression position make
        // rustc warn that it ignores the trailing ones.
        Err(errors) => compile_errors(errors),
    }
}

#[proc_macro]
pub fn app(input: TokenStream) -> TokenStream {
    match app::expand_app(input) {
        Ok(ts) => ts,
        Err(errors) => compile_errors(errors),
    }
}
