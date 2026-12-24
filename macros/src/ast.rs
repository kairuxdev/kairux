//! AST for the `ui!` declarative syntax (Phase M02).
//!
//! The grammar (see `docs/modernization/declarative-ui-spec.md`):
//!
//! ```text
//! Ui       := [CtxExpr ';'] Root
//! Root     := Node | If
//! Node     := Path [ '(' Args ')' ] [ '{' Body '}' ]
//! Body     := (Prop | Child)*
//! Prop     := snake_ident ':' Expr (',' | lookahead-end)
//! Child    := Node | 'if' Expr Block ['else' (Block | If)]
//!                  | 'for' Pattern 'in' Expr Block
//! Expr     := Rust tokens with group nesting preserved
//! ```

use proc_macro::{Span, TokenStream, TokenTree};

#[derive(Debug)]
pub struct Node {
    /// Full written path (`crate::ProductCard`, `Column`, ...).
    pub path: Vec<TokenTree>,
    /// Last-segment name (registry lookup key).
    pub name: String,
    pub name_span: Span,
    /// Positional constructor arguments (each a token slice).
    pub args: Vec<TokenStream>,
    pub args_span: Option<Span>,
    pub props: Vec<Prop>,
    pub children: Vec<Child>,
}

#[derive(Debug)]
pub struct Prop {
    pub name: String,
    pub name_span: Span,
    /// Value sub-expressions (arity per the component spec;
    /// multi-arg setters split on top-level commas).
    pub values: Vec<TokenStream>,
    /// Span of the first value token (diagnostics).
    pub value_span: Span,
}

#[derive(Debug)]
pub enum Child {
    Node(Box<Node>),
    If {
        cond: TokenStream,
        then_body: Vec<Child>,
        else_body: Option<Vec<Child>>,
    },
    For {
        pattern: TokenStream,
        iter: TokenStream,
        body: Vec<Child>,
        span: Span,
    },
}

impl Node {
    pub fn prop<'a>(&'a self, name: &str) -> Option<&'a Prop> {
        self.props.iter().find(|p| p.name == name)
    }
}
