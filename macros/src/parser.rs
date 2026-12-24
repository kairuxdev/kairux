//! Hand-written recursive-descent parser over `proc_macro`
//! token trees (std only — no syn/quote/proc-macro2).
//!
//! Rust expressions are preserved as raw token slices;
//! only the DSL structure (components, props, children,
//! control flow) is interpreted. Group nesting (calls,
//! closures bodies, arrays...) is single `TokenTree`s, so
//! top-level commas are reliable separators outside the
//! documented exceptions (closure parameter pipes are
//! tracked; generic angle brackets are not — wrap such
//! expressions in parentheses).

use proc_macro::{Delimiter, Span, TokenStream, TokenTree};

use crate::ast::{Child, Node, Prop};
use crate::registry;

pub struct Diag {
    pub message: String,
    pub span: Span,
}

type PResult<T> = Result<T, Diag>;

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

fn is_punct(tt: &TokenTree, ch: char) -> bool {
    matches!(tt, TokenTree::Punct(p) if p.as_char() == ch)
}

fn is_single_colon(tt: &TokenTree) -> bool {
    // A lone ':' separator (not the first half of '::',
    // which is Joint-spaced).
    matches!(tt, TokenTree::Punct(p) if p.as_char() == ':' && p.spacing() == proc_macro::Spacing::Alone)
}

fn group(tt: &TokenTree) -> Option<(Delimiter, TokenStream)> {
    match tt {
        TokenTree::Group(g) => Some((g.delimiter(), g.stream())),
        _ => None,
    }
}

fn span_of(tt: &TokenTree) -> Span {
    tt.span()
}

fn is_snake(name: &str) -> bool {
    name.chars()
        .next()
        .is_some_and(|c| c.is_ascii_lowercase() || c == '_')
}

struct Cursor<'a> {
    trees: &'a [TokenTree],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(trees: &'a [TokenTree]) -> Self {
        Self { trees, pos: 0 }
    }

    fn peek(&self) -> Option<&'a TokenTree> {
        self.trees.get(self.pos)
    }

    fn peek_at(&self, offset: usize) -> Option<&'a TokenTree> {
        self.trees.get(self.pos + offset)
    }

    fn bump(&mut self) -> Option<&'a TokenTree> {
        let tt = self.trees.get(self.pos);
        if tt.is_some() {
            self.pos += 1;
        }
        tt
    }

    fn at_end(&self) -> bool {
        self.pos >= self.trees.len()
    }

    fn end_span(&self) -> Span {
        self.trees
            .last()
            .map(span_of)
            .unwrap_or_else(Span::call_site)
    }

    /// Property start: snake_case ident followed by a lone ':'.
    fn prop_start_at(&self, at: usize) -> bool {
        let Some(name) = self.trees.get(at).and_then(ident_str) else {
            return false;
        };
        is_snake(&name) && self.trees.get(at + 1).is_some_and(is_single_colon)
    }

    /// Component-node start: a path (ident ('::' ident)*)
    /// followed by a paren or brace group.
    fn node_start_at(&self, at: usize) -> bool {
        let mut i = at;
        let Some(first) = self.trees.get(i).and_then(ident_str) else {
            return false;
        };
        if first == "if" || first == "for" || first == "else" {
            return false;
        }
        i += 1;
        while self.trees.get(i).is_some_and(|t| is_punct(t, ':'))
            && self.trees.get(i + 1).is_some_and(|t| is_punct(t, ':'))
        {
            i += 2;
            if self.trees.get(i).and_then(ident_str).is_none() {
                return false;
            }
            i += 1;
        }
        matches!(
            self.trees.get(i).and_then(group),
            Some((Delimiter::Parenthesis, _)) | Some((Delimiter::Brace, _))
        )
    }
}

fn collect_stream(trees: &[TokenTree]) -> TokenStream {
    trees.iter().cloned().collect()
}

/// Splits a parenthesized argument list on top-level commas.
fn split_args(inner: &[TokenTree], span: Span) -> PResult<Vec<TokenStream>> {
    let mut args = Vec::new();
    let mut current: Vec<TokenTree> = Vec::new();
    let mut pipe_depth = 0i32;
    for tt in inner {
        if is_punct(tt, '|') {
            pipe_depth = if pipe_depth == 0 { 1 } else { 0 };
            current.push(tt.clone());
            continue;
        }
        if is_punct(tt, ',') && pipe_depth == 0 {
            args.push(collect_stream(&current));
            current.clear();
            continue;
        }
        current.push(tt.clone());
    }
    if !current.is_empty() || args.is_empty() {
        if current.is_empty() && !args.is_empty() {
            // Trailing comma: drop the empty tail.
        } else {
            args.push(collect_stream(&current));
        }
    }
    for arg in &args {
        if arg.is_empty() {
            return Err(err("empty argument in component call", span));
        }
    }
    Ok(args)
}

struct ParsedBody {
    props: Vec<Prop>,
    children: Vec<Child>,
}

fn parse_component(cur: &mut Cursor) -> PResult<Node> {
    let first = cur
        .bump()
        .ok_or_else(|| err("expected a component name", cur.end_span()))?;
    let mut path = vec![first.clone()];
    let mut name =
        ident_str(first).ok_or_else(|| err("expected a component name", span_of(first)))?;
    loop {
        let is_colon_colon = is_punct(cur.peek_at(0).unwrap_or(&dummy()), ':')
            && cur.peek_at(1).is_some_and(|t| is_punct(t, ':'));
        if !is_colon_colon {
            break;
        }
        cur.bump();
        cur.bump();
        let seg = cur
            .bump()
            .ok_or_else(|| err("expected a path segment after '::'", cur.end_span()))?;
        name = ident_str(seg)
            .ok_or_else(|| err("expected a path segment after '::'", span_of(seg)))?;
        path.push(seg.clone());
    }
    let name_span = span_of(path.last().unwrap());

    let mut args: Vec<TokenStream> = Vec::new();
    let mut args_span = None;
    if let Some((Delimiter::Parenthesis, inner)) = cur.peek().and_then(group) {
        let inner_trees: Vec<TokenTree> = inner.into_iter().collect();
        args_span = Some(span_of(cur.peek().unwrap()));
        args = split_args(&inner_trees, name_span)?;
        cur.bump();
    }

    let mut props = Vec::new();
    let mut children = Vec::new();
    if let Some((Delimiter::Brace, inner)) = cur.peek().and_then(group) {
        let inner_trees: Vec<TokenTree> = inner.into_iter().collect();
        cur.bump();
        let body = parse_body(&inner_trees, &name)?;
        props = body.props;
        children = body.children;
    }

    Ok(Node {
        path,
        name,
        name_span,
        args,
        args_span,
        props,
        children,
    })
}

/// Parses a value that is, as a whole, one framework
/// component (`Text("hi")`, `AppBar { title: "hi" }`).
///
/// `None` means the value is an ordinary Rust expression. That
/// includes complete Rust struct literals, recognized by a
/// `..base` tail or a `modifiers:` field, neither of which
/// exists in the declarative grammar.
pub fn parse_value_component(value: &TokenStream) -> Option<PResult<Node>> {
    let trees: Vec<TokenTree> = value.clone().into_iter().collect();
    let mut end = 0;
    let mut name = trees.first().and_then(ident_str)?;
    end += 1;
    while trees.get(end).is_some_and(|t| is_punct(t, ':'))
        && trees.get(end + 1).is_some_and(|t| is_punct(t, ':'))
    {
        name = trees.get(end + 2).and_then(ident_str)?;
        end += 3;
    }
    if !registry::is_value_component(&name) {
        return None;
    }
    let groups_from = end;
    if let Some((Delimiter::Parenthesis, _)) = trees.get(end).and_then(group) {
        end += 1;
    }
    if let Some((Delimiter::Brace, inner)) = trees.get(end).and_then(group) {
        let inner: Vec<TokenTree> = inner.into_iter().collect();
        let rust_literal = inner.windows(2).enumerate().any(|(i, pair)| {
            let base = is_punct(&pair[0], '.')
                && is_punct(&pair[1], '.')
                && (i == 0 || is_punct(&inner[i - 1], ','));
            let field =
                ident_str(&pair[0]).as_deref() == Some("modifiers") && is_single_colon(&pair[1]);
            base || field
        });
        if rust_literal {
            return None;
        }
        end += 1;
    }
    if end == groups_from || end != trees.len() {
        return None;
    }
    Some(parse_component(&mut Cursor::new(&trees)))
}

fn dummy() -> TokenTree {
    TokenTree::Punct(proc_macro::Punct::new(',', proc_macro::Spacing::Alone))
}

fn parse_body(trees: &[TokenTree], component: &str) -> PResult<ParsedBody> {
    let mut cur = Cursor::new(trees);
    let mut props = Vec::new();
    let mut children = Vec::new();
    while !cur.at_end() {
        let head = ident_str(cur.peek().unwrap()).unwrap_or_default();
        if head == "if" {
            children.push(parse_if(&mut cur)?);
        } else if head == "for" {
            children.push(parse_for(&mut cur)?);
        } else if cur.prop_start_at(cur.pos) {
            props.push(parse_prop(&mut cur, component)?);
        } else if cur.node_start_at(cur.pos) {
            children.push(Child::Node(Box::new(parse_component(&mut cur)?)));
        } else {
            return Err(err(
                format!(
                    "unexpected token in {component} body; expected a property (snake_case:), \
                     a child component, `if`, or `for`"
                ),
                span_of(cur.peek().unwrap()),
            ));
        }
    }
    Ok(ParsedBody { props, children })
}

fn parse_prop(cur: &mut Cursor, component: &str) -> PResult<Prop> {
    let name_tt = cur.bump().unwrap();
    let name = ident_str(name_tt).unwrap();
    let name_span = span_of(name_tt);
    // ':' guaranteed by prop_start_at.
    cur.bump();
    let arity = registry::prop_arity(component, &name);
    let mut values = Vec::new();
    let mut value_span = name_span;
    // Multi-arg props also accept one parenthesized tuple:
    // `range: (0.0, 100.0)` unwraps to the same sub-values
    // as bare `range: 0.0, 100.0`.
    if arity > 1
        && let Some((Delimiter::Parenthesis, inner)) = cur.peek().and_then(group)
    {
        let inner_trees: Vec<TokenTree> = inner.into_iter().collect();
        let span = span_of(cur.peek().unwrap());
        cur.bump();
        values = split_args(&inner_trees, span)?;
        if values.len() != arity {
            return Err(err(
                format!(
                    "property `{name}` of {component} expects {arity} values, found {}",
                    values.len()
                ),
                span,
            ));
        }
        if cur.peek().is_some_and(|t| is_punct(t, ',')) {
            cur.bump();
        }
        return Ok(Prop {
            name,
            name_span,
            values,
            value_span: span,
        });
    }
    for sub in 0..arity {
        let (value, span) = collect_value(cur, sub + 1 == arity)?;
        if sub == 0 {
            value_span = span;
        }
        values.push(value);
        if sub + 1 < arity {
            // collect_value stopped at the separator comma.
            match cur.bump() {
                Some(tt) if is_punct(tt, ',') => {}
                other => {
                    let span = other.map(span_of).unwrap_or(name_span);
                    return Err(err(
                        format!(
                            "property `{name}` of {component} expects {arity} comma-separated values"
                        ),
                        span,
                    ));
                }
            }
        }
    }
    // Optional trailing comma after the value (separator
    // before the next prop/child is consumed when present
    // and followed by a prop/node/keyword/end).
    if cur.peek().is_some_and(|t| is_punct(t, ',')) {
        cur.bump();
    }
    Ok(Prop {
        name,
        name_span,
        values,
        value_span,
    })
}

/// Collects one value sub-expression: tokens until a
/// top-level comma (separator), a prop/node start
/// lookahead, `if`/`for` keyword at this level, or end.
/// Returns the tokens and the span of the first token.
/// `last_sub` distinguishes the final sub-expression:
/// for non-final subs only a comma terminates (values of
/// multi-arg setters are comma-separated by construction).
fn collect_value(cur: &mut Cursor, last_sub: bool) -> PResult<(TokenStream, Span)> {
    let mut out: Vec<TokenTree> = Vec::new();
    let mut pipe_depth = 0i32;
    // `if`-expression-as-value state: while the header/branches
    // are incomplete, sibling lookaheads must not fire (the
    // condition ident before `{` reads as a node start, and the
    // `else` belongs to the value). Complete once an `else`
    // branch block closes; a further `else` reopens it.
    let mut seen_else = false;
    let mut if_complete = false;
    let start_span = cur.peek().map(span_of).unwrap_or_else(Span::call_site);
    while let Some(tt) = cur.peek() {
        if pipe_depth == 0 {
            if is_punct(tt, ',') {
                break;
            }
            if last_sub && !out.is_empty() {
                let value_is_if = matches!(
                    out.first(),
                    Some(TokenTree::Ident(id)) if id.to_string() == "if"
                );
                let in_if_header = value_is_if && !if_complete;
                if !in_if_header {
                    let here = cur.pos;
                    // Continuation guard: after a punctuation token
                    // (`a.method(..)`, `a::path`, `a + b(..)`) the next
                    // ident belongs to this value, never to a sibling
                    // prop/node — `PILL.mix(ACCENT, p)` must not stop
                    // at `mix`, which a bare lookahead reads as a
                    // component-node start.
                    let prev_is_punct = matches!(out.last(), Some(TokenTree::Punct(_)));
                    if !prev_is_punct && (cur.prop_start_at(here) || cur.node_start_at(here)) {
                        break;
                    }
                    if let Some(word) = ident_str(tt) {
                        let kw_break = if word == "else" {
                            !value_is_if
                        } else {
                            word == "if" || word == "for"
                        };
                        if kw_break {
                            break;
                        }
                    }
                }
            }
        }
        if is_punct(tt, '|') {
            pipe_depth = if pipe_depth == 0 { 1 } else { 0 };
        }
        // Track `if`-value state from the token being consumed.
        if matches!(out.first(), Some(TokenTree::Ident(id)) if id.to_string() == "if")
            || ident_str(tt).as_deref() == Some("if")
        {
            if ident_str(tt).as_deref() == Some("else") {
                seen_else = true;
                if_complete = false;
            } else if seen_else
                && matches!(tt, TokenTree::Group(g) if g.delimiter() == Delimiter::Brace)
            {
                if_complete = true;
            }
        }
        out.push(cur.bump().unwrap().clone());
    }
    if out.is_empty() {
        return Err(err("expected a value expression", start_span));
    }
    Ok((collect_stream(&out), start_span))
}

/// Finds the brace group that opens an if/for block:
/// the first `Delimiter::Brace` group whose following token
/// cannot continue a condition expression (end of the
/// enclosing body, `else`, or a following prop/node start).
/// Struct literals in conditions therefore need parentheses
/// (documented limitation).
fn collect_until_block(cur: &mut Cursor) -> PResult<(Vec<TokenTree>, TokenStream, Span)> {
    let mut i = cur.pos;
    while i < cur.trees.len() {
        if let Some((Delimiter::Brace, _)) = group(&cur.trees[i]) {
            let after_ok = match cur.trees.get(i + 1) {
                None => true,
                Some(next) => {
                    ident_str(next).as_deref() == Some("else")
                        || cur.prop_start_at(i + 1)
                        || cur.node_start_at(i + 1)
                        || matches!(ident_str(next).as_deref(), Some("if") | Some("for"))
                }
            };
            if after_ok {
                let head: Vec<TokenTree> = cur.trees[cur.pos..i].to_vec();
                let block_tt = cur.trees[i].clone();
                let (Delimiter::Brace, inner) = group(&block_tt).unwrap() else {
                    unreachable!()
                };
                cur.pos = i + 1;
                return Ok((head, inner, span_of(&block_tt)));
            }
        }
        i += 1;
    }
    Err(err(
        "expected a `{ ... }` block",
        cur.trees
            .last()
            .map(span_of)
            .unwrap_or_else(Span::call_site),
    ))
}

/// Control-flow bodies contain children only: a property
/// written there would have no builder to apply to, so it
/// is a grammar error (never silently dropped).
fn children_only(body: ParsedBody, where_: &str) -> PResult<Vec<Child>> {
    if let Some(prop) = body.props.first() {
        return Err(err(
            format!(
                "property `{}` is not allowed inside a `{where_}` block; properties belong to a component body",
                prop.name
            ),
            prop.name_span,
        ));
    }
    Ok(body.children)
}

fn parse_if(cur: &mut Cursor) -> PResult<Child> {
    let kw = cur.bump().unwrap(); // `if`
    let span = span_of(kw);
    let (cond_trees, then_stream, _) = collect_until_block(cur)?;
    let then_trees: Vec<TokenTree> = then_stream.into_iter().collect();
    let then_body = children_only(parse_body(&then_trees, "if")?, "if")?;
    let mut else_body = None;
    if cur.peek().and_then(ident_str).as_deref() == Some("else") {
        cur.bump();
        if cur.peek().and_then(ident_str).as_deref() == Some("if") {
            let nested = parse_if(cur)?;
            else_body = Some(vec![nested]);
        } else if let Some((Delimiter::Brace, inner)) = cur.peek().and_then(group) {
            let inner_trees: Vec<TokenTree> = inner.into_iter().collect();
            cur.bump();
            else_body = Some(children_only(parse_body(&inner_trees, "else")?, "else")?);
        } else {
            return Err(err(
                "expected a block or `if` after `else`",
                cur.peek().map(span_of).unwrap_or(span),
            ));
        }
    }
    Ok(Child::If {
        cond: collect_stream(&cond_trees),
        then_body,
        else_body,
        span,
    })
}

fn parse_for(cur: &mut Cursor) -> PResult<Child> {
    let kw = cur.bump().unwrap(); // `for`
    let span = span_of(kw);
    // Pattern: tokens until the `in` keyword at this level.
    let mut pattern: Vec<TokenTree> = Vec::new();
    loop {
        match cur.peek() {
            None => {
                return Err(err(
                    "expected `in` in for loop",
                    cur.trees.last().map(span_of).unwrap_or(span),
                ));
            }
            Some(tt) if ident_str(tt).as_deref() == Some("in") => {
                cur.bump();
                break;
            }
            Some(_) => pattern.push(cur.bump().unwrap().clone()),
        }
    }
    if pattern.is_empty() {
        return Err(err("expected a pattern in for loop", span));
    }
    let (iter_trees, body_stream, _) = collect_until_block(cur)?;
    let body_trees: Vec<TokenTree> = body_stream.into_iter().collect();
    let body = children_only(parse_body(&body_trees, "for")?, "for")?;
    Ok(Child::For {
        pattern: collect_stream(&pattern),
        iter: collect_stream(&iter_trees),
        body,
        span,
    })
}

/// Parses the full `ui!` input.
///
/// Returns the optional context expression tokens (for the
/// `ui!(ctx; …)` form) and the root child list (exactly one
/// node, or one `if` for root-level conditionals).
pub fn parse_ui(input: TokenStream) -> PResult<(Option<TokenStream>, Vec<Child>)> {
    // proc-macro invocation delimiters are consumed by the
    // invocation syntax itself: `ui!{ ... }` hands us the
    // inner tokens directly, and `ui!(ctx; ...)` hands us
    // `ctx ; ...`. There is no wrapping group to unwrap.
    let trees: Vec<TokenTree> = input.into_iter().collect();
    if trees.is_empty() {
        return Err(err("ui! requires a component", Span::call_site()));
    }
    // Context form: ui!(ctx_expr; <root>) — a top-level ';'
    // before any brace group separates the context.
    let mut semi = None;
    for (i, tt) in trees.iter().enumerate() {
        if is_punct(tt, ';') {
            semi = Some(i);
            break;
        }
        if matches!(group(tt), Some((Delimiter::Brace, _))) {
            break;
        }
    }
    match semi {
        Some(semi) => {
            let ctx_trees = &trees[..semi];
            validate_ctx_expr(ctx_trees)?;
            let rest = &trees[semi + 1..];
            if rest.is_empty() {
                return Err(err(
                    "expected a component after the context expression",
                    span_of(&trees[semi]),
                ));
            }
            let body = parse_root_body(rest)?;
            Ok((Some(collect_stream(ctx_trees)), body))
        }
        None => {
            let body = parse_root_body(&trees)?;
            Ok((None, body))
        }
    }
}

fn parse_root_body(trees: &[TokenTree]) -> PResult<Vec<Child>> {
    if trees.is_empty() {
        return Err(err(
            "ui! requires exactly one root component",
            Span::call_site(),
        ));
    }
    let mut cur = Cursor::new(trees);
    let first = ident_str(cur.peek().unwrap()).unwrap_or_default();
    let root = if first == "if" {
        parse_if(&mut cur)?
    } else if cur.node_start_at(0) {
        Child::Node(Box::new(parse_component(&mut cur)?))
    } else {
        return Err(err(
            "ui! requires a single root component (PascalCase) or an `if`",
            span_of(cur.peek().unwrap()),
        ));
    };
    if !cur.at_end() {
        return Err(err(
            "unexpected tokens after the ui! root; wrap siblings in a container such as Column",
            span_of(cur.peek().unwrap()),
        ));
    }
    Ok(vec![root])
}

fn validate_ctx_expr(trees: &[TokenTree]) -> PResult<()> {
    // Accepted shape: ident ('.' ident)* — a variable or
    // field path the expansion reborrows as `&mut *expr`.
    if trees.is_empty() {
        return Err(err(
            "expected a context expression before ';' (e.g. `ctx`)",
            Span::call_site(),
        ));
    }
    let mut expect_ident = true;
    for tt in trees {
        if expect_ident {
            if ident_str(tt).is_none() {
                return Err(err(
                    "ui!(ctx; …) expects a context variable or field path before ';'",
                    span_of(tt),
                ));
            }
            expect_ident = false;
        } else if is_punct(tt, '.') {
            expect_ident = true;
        } else {
            return Err(err(
                "ui!(ctx; …) expects a context variable or field path before ';'",
                span_of(tt),
            ));
        }
    }
    if expect_ident {
        return Err(err(
            "ui!(ctx; …) context expression ends with '.'",
            span_of(trees.last().unwrap()),
        ));
    }
    Ok(())
}
