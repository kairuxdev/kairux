//! Expansion of the parsed `ui!` AST into calls against
//! the existing builder API (`Widget`/`CtxWidget`).
//!
//! Every node expands to a block expression producing a
//! `View` via the component's own builder — no runtime
//! interpreter, no second tree. Children are applied as
//! statements on a mutable builder temporary so `if`/`for`
//! control flow can mutate it in place.

use proc_macro::{Delimiter, Ident, Literal, Punct, Spacing, Span, TokenStream, TokenTree};

use crate::ast::{Child, Node};
use crate::parser::{self, Diag};
use crate::registry::{self, ChildrenKind, CompSpec, CtorKind, PropKind};

fn diag(message: impl Into<String>, span: Span) -> Diag {
    Diag {
        message: message.into(),
        span,
    }
}

fn ident(name: &str, span: Span) -> TokenTree {
    TokenTree::Ident(Ident::new(name, span))
}

fn punct(ch: char, span: Span) -> TokenTree {
    let mut p = Punct::new(ch, Spacing::Alone);
    p.set_span(span);
    TokenTree::Punct(p)
}

/// `::` as two puncts (first Joint, as the lexer emits).
fn colon2(span: Span) -> [TokenTree; 2] {
    let mut first = Punct::new(':', Spacing::Joint);
    first.set_span(span);
    let mut second = Punct::new(':', Spacing::Alone);
    second.set_span(span);
    [TokenTree::Punct(first), TokenTree::Punct(second)]
}

fn literal_f32(value: f32, span: Span) -> TokenTree {
    let mut lit = Literal::f32_unsuffixed(value);
    lit.set_span(span);
    TokenTree::Literal(lit)
}

fn group(delim: Delimiter, inner: TokenStream) -> TokenTree {
    let mut g = proc_macro::Group::new(delim, inner);
    g.set_span(Span::mixed_site());
    TokenTree::Group(g)
}

/// `::kairux::seg::seg...` path tokens (crate-rooted;
/// renamed-dependency use is a documented limitation).
fn kairux_path(segments: &[&str], span: Span) -> Vec<TokenTree> {
    let mut out: Vec<TokenTree> = colon2(span).to_vec();
    out.push(ident("kairux", span));
    for seg in segments.iter() {
        out.extend(colon2(span));
        out.push(ident(seg, span));
    }
    out
}

fn stream(tokens: Vec<TokenTree>) -> TokenStream {
    tokens.into_iter().collect()
}

fn join_commas(parts: &[TokenStream], span: Span) -> TokenStream {
    let mut out: Vec<TokenTree> = Vec::new();
    for (i, part) in parts.iter().enumerate() {
        if i > 0 {
            out.push(punct(',', span));
        }
        out.extend(part.clone());
    }
    stream(out)
}

/// Entry: parse + expand + collect diagnostics.
pub fn expand_ui(input: TokenStream) -> Result<TokenStream, Vec<Diag>> {
    let (ctx, roots) = match parser::parse_ui(input) {
        Ok(parsed) => parsed,
        Err(d) => return Err(vec![d]),
    };
    if roots.len() != 1 {
        return Err(vec![diag(
            "ui! requires exactly one root component",
            Span::call_site(),
        )]);
    }
    let mut errors = Vec::new();
    let expanded = expand_root(&roots[0], ctx.as_ref(), &mut errors);
    if errors.is_empty() {
        Ok(expanded)
    } else {
        Err(errors)
    }
}

fn expand_root(root: &Child, ctx: Option<&TokenStream>, errors: &mut Vec<Diag>) -> TokenStream {
    match root {
        Child::Node(node) => expand_node(node, ctx, errors),
        Child::If {
            cond,
            then_body,
            else_body,
            ..
        } => {
            let then_expr = single_child_expr(then_body, ctx, errors, "if branch");
            let else_expr = match else_body {
                Some(body) => single_child_expr(body, ctx, errors, "else branch"),
                None => {
                    errors.push(diag(
                        "root `if` in ui! requires an else branch \
                         (each branch must produce the root view)",
                        Span::call_site(),
                    ));
                    empty_block()
                }
            };
            stream(vec![
                ident("if", Span::mixed_site()),
                group(Delimiter::Parenthesis, cond.clone()),
                group(Delimiter::Brace, then_expr),
                ident("else", Span::mixed_site()),
                group(Delimiter::Brace, else_expr),
            ])
        }
        Child::For { span, .. } => {
            errors.push(diag(
                "a `for` loop cannot be the ui! root (it produces zero or more children, not one view); wrap it in a container such as Column",
                *span,
            ));
            empty_block()
        }
    }
}

fn empty_block() -> TokenStream {
    stream(vec![group(Delimiter::Brace, TokenStream::new())])
}

fn single_child_expr(
    body: &[Child],
    ctx: Option<&TokenStream>,
    errors: &mut Vec<Diag>,
    what: &str,
) -> TokenStream {
    match body {
        [Child::Node(node)] => expand_node(node, ctx, errors),
        _ => {
            errors.push(diag(
                format!("{what} must contain exactly one component"),
                Span::call_site(),
            ));
            empty_block()
        }
    }
}

fn builder_temp() -> Ident {
    Ident::new("__ui_builder", Span::mixed_site())
}

/// Reborrowed context expression: `&mut *<ctx>`.
fn ctx_borrow(ctx: &TokenStream) -> TokenStream {
    let mut out = vec![
        punct('&', Span::mixed_site()),
        ident("mut", Span::mixed_site()),
        punct('*', Span::mixed_site()),
    ];
    out.extend(ctx.clone());
    stream(out)
}

fn expand_node(node: &Node, ctx: Option<&TokenStream>, errors: &mut Vec<Diag>) -> TokenStream {
    match registry::spec_for(&node.name) {
        Some(spec) => expand_known(node, &spec, ctx, errors, false),
        None => expand_generic(node, ctx, errors),
    }
}

/// Expands a slot value: a component goes through the same
/// path as a child, anything else is the Rust expression as
/// written. `keep_builder` names the component whose builder is
/// passed unbuilt, for setters that need its configuration.
fn expand_slot(
    value: &TokenStream,
    ctx: Option<&TokenStream>,
    errors: &mut Vec<Diag>,
    keep_builder: Option<&str>,
) -> TokenStream {
    match parser::parse_value_component(value) {
        None => value.clone(),
        Some(Err(d)) => {
            errors.push(d);
            empty_block()
        }
        Some(Ok(node)) => match registry::spec_for(&node.name) {
            Some(spec) if keep_builder == Some(node.name.as_str()) => {
                expand_known(&node, &spec, ctx, errors, true)
            }
            _ => expand_node(&node, ctx, errors),
        },
    }
}

fn finish(builder: Ident, ctx: Option<&TokenStream>, qualified_widget: bool) -> TokenStream {
    if let Some(ctx) = ctx {
        // Fully-qualified `CtxWidget` dispatch: the method
        // name also exists on `Widget` (default impl), so
        // `.build_with_context(..)` is ambiguous (E0034).
        // The blanket impl routes pure widgets to
        // `Widget::build_with_context` and manual impls to
        // their stateful `build(ctx)`, preserving order.
        let mut out: Vec<TokenTree> = kairux_path(&["CtxWidget"], Span::mixed_site());
        out.extend(colon2(Span::mixed_site()));
        out.push(ident("build_with_context", Span::mixed_site()));
        let mut args = vec![TokenTree::Ident(builder), punct(',', Span::mixed_site())];
        args.extend(ctx_borrow(ctx));
        out.push(group(Delimiter::Parenthesis, stream(args)));
        stream(out)
    } else if qualified_widget {
        // `Scaffold::build(&theme)` shadows `Widget::build`
        // in method resolution; dispatch through the trait.
        let mut out: Vec<TokenTree> = kairux_path(&["Widget"], Span::mixed_site());
        out.extend(colon2(Span::mixed_site()));
        out.push(ident("build", Span::mixed_site()));
        out.push(group(
            Delimiter::Parenthesis,
            stream(vec![TokenTree::Ident(builder)]),
        ));
        stream(out)
    } else {
        let mut core = stream(vec![TokenTree::Ident(builder)]);
        let call = vec![
            punct('.', Span::mixed_site()),
            ident("build", Span::mixed_site()),
            group(Delimiter::Parenthesis, TokenStream::new()),
        ];
        core.extend(call);
        core
    }
}

/// Wraps statements + final builder expression in a block.
fn block(statements: TokenStream, final_expr: TokenStream) -> TokenStream {
    let mut inner = statements;
    inner.extend(final_expr);
    stream(vec![group(Delimiter::Brace, inner)])
}

fn expand_known(
    node: &Node,
    spec: &CompSpec,
    ctx: Option<&TokenStream>,
    errors: &mut Vec<Diag>,
    keep_builder: bool,
) -> TokenStream {
    // Context requirement for stateful components.
    if spec.stateful && ctx.is_none() {
        errors.push(diag(
            format!(
                "{} keeps state and requires a build context; use the ui!(ctx; ...) form",
                node.name
            ),
            node.name_span,
        ));
    }

    // Property validation: duplicates + unknowns + closures.
    let mut seen: Vec<&str> = Vec::new();
    for prop in &node.props {
        if seen.contains(&prop.name.as_str()) {
            errors.push(diag(
                format!("duplicate property `{}`", prop.name),
                prop.name_span,
            ));
        }
        seen.push(&prop.name);
        if prop.name != "key"
            && prop.name != "id"
            && !spec.props.iter().any(|p| p.name == prop.name)
        {
            let known: Vec<&str> = spec.props.iter().map(|p| p.name).collect();
            errors.push(diag(
                format!(
                    "unknown property `{}` for {}; known properties: {}",
                    prop.name,
                    node.name,
                    known.join(", ")
                ),
                prop.name_span,
            ));
        }
        if node.name == "Button"
            && matches!(prop.name.as_str(), "id" | "on_click" | "callback")
            && seen
                .iter()
                .filter(|&&p| matches!(p, "id" | "on_click" | "callback"))
                .count()
                > 1
        {
            errors.push(diag(
                "choose exactly one of id, on_click or callback",
                prop.name_span,
            ));
        }
        if ctx.is_none()
            && (prop.name == "callback"
                || (prop.name == "on_click" && is_closure_start(&prop.values[0])))
        {
            errors.push(diag(
                "closure handlers require ui!(ctx; ...) and a zero-argument callback",
                prop.value_span,
            ));
        }
    }

    let builder = builder_temp();
    let mut statements: Vec<TokenTree> = Vec::new();
    let push_stmt = |statements: &mut Vec<TokenTree>, mut stmt: TokenStream| {
        stmt.extend(std::iter::once(punct(';', Span::mixed_site())));
        statements.extend(stmt);
    };

    // Constructor tokens (may consume key/id/width/height props).
    construct(node, spec, ctx, errors, &mut statements, &builder);
    // (construct() emits the `let mut` binding into statements.)

    // Ordinary props in source order.
    for prop in &node.props {
        if is_consumed(node, spec, &prop.name) {
            continue;
        }
        let Some(pspec) = spec.props.iter().find(|p| p.name == prop.name) else {
            continue; // already diagnosed above
        };
        match pspec.kind {
            PropKind::Flag => {
                if is_true_literal(&prop.values[0]) {
                    push_stmt(
                        &mut statements,
                        call_chain(
                            builder.clone(),
                            vec![(pspec.setter, TokenStream::new())],
                            Span::mixed_site(),
                        ),
                    );
                } else if !is_false_literal(&prop.values[0]) {
                    errors.push(diag(
                        format!(
                            "flag property `{}` expects a `true`/`false` literal",
                            prop.name
                        ),
                        prop.value_span,
                    ));
                }
            }
            PropKind::LengthProp => {
                let mut args = Vec::new();
                for value in &prop.values {
                    match transform_length(value, prop.value_span) {
                        Ok(ts) => args.push(ts),
                        Err(d) => errors.push(d),
                    }
                }
                push_stmt(
                    &mut statements,
                    call_chain(
                        builder.clone(),
                        vec![(pspec.setter, join_commas(&args, prop.value_span))],
                        prop.value_span,
                    ),
                );
            }
            PropKind::WholePx => {
                let mut args = Vec::new();
                for value in &prop.values {
                    match transform_whole_px(value, prop.value_span) {
                        Ok(ts) => args.push(ts),
                        Err(d) => errors.push(d),
                    }
                }
                statements.extend(casting_call(call_chain(
                    builder.clone(),
                    vec![(pspec.setter, join_commas(&args, prop.value_span))],
                    prop.value_span,
                )));
            }
            PropKind::AsF32 => {
                let mut args = Vec::new();
                for value in &prop.values {
                    args.push(transform_as_f32(value, prop.value_span));
                }
                statements.extend(casting_call(call_chain(
                    builder.clone(),
                    vec![(pspec.setter, join_commas(&args, prop.value_span))],
                    prop.value_span,
                )));
            }
            PropKind::Slot => {
                // `Scaffold::appbar` places the bar itself, so it
                // receives the configured `AppBar`, not its view.
                let keep = (pspec.name == "appbar").then_some("AppBar");
                let arg = expand_slot(&prop.values[0], ctx, errors, keep);
                push_stmt(
                    &mut statements,
                    call_chain(builder.clone(), vec![(pspec.setter, arg)], prop.value_span),
                );
            }
            PropKind::Plain => {
                if node.name == "Button"
                    && (prop.name == "callback"
                        || (prop.name == "on_click" && is_closure_start(&prop.values[0])))
                    && let Some(ctx) = ctx
                {
                    // A track_caller in generated code sees the enclosing
                    // invocation, not distinct properties in that invocation.
                    let span = prop.name_span;
                    let mut site = Literal::string(&format!(
                        "{}:{}:{}",
                        span.file(),
                        span.line(),
                        span.column()
                    ));
                    site.set_span(span);
                    let args = join_commas(
                        &[
                            ctx_borrow(ctx),
                            TokenTree::Literal(site).into(),
                            prop.values[0].clone(),
                        ],
                        prop.value_span,
                    );
                    push_stmt(
                        &mut statements,
                        call_chain(builder.clone(), vec![("callback", args)], prop.value_span),
                    );
                    continue;
                }
                push_stmt(
                    &mut statements,
                    call_chain(
                        builder.clone(),
                        vec![(pspec.setter, join_commas(&prop.values, prop.value_span))],
                        prop.value_span,
                    ),
                );
            }
        }
    }

    // Children per kind.
    match spec.children {
        ChildrenKind::None => {
            if !node.children.is_empty() {
                errors.push(diag(
                    format!("{} does not accept children", node.name),
                    node.name_span,
                ));
            }
        }
        ChildrenKind::Many => {
            for child in &node.children {
                let stmt = expand_child_stmt(&builder, child, ctx, errors);
                statements.extend(stmt);
            }
        }
        ChildrenKind::SingleSetter => match node.children.len() {
            0 => {}
            1 => match &node.children[0] {
                Child::Node(child_node) => {
                    let child_expr = expand_node(child_node, ctx, errors);
                    statements.extend(apply_child(&builder, child_expr, ctx, errors));
                }
                _ => errors.push(diag(
                    format!(
                        "{} accepts a single child; control-flow children are not supported here \
                             (wrap them in a container such as Column)",
                        node.name
                    ),
                    node.name_span,
                )),
            },
            _ => errors.push(diag(
                format!(
                    "{} accepts exactly one child, found {}",
                    node.name,
                    node.children.len()
                ),
                node.name_span,
            )),
        },
        ChildrenKind::SingleCtor => {
            // Consumed as the constructor argument in construct().
        }
    }

    let result = if keep_builder {
        stream(vec![TokenTree::Ident(builder)])
    } else {
        finish(builder, ctx, node.name == "Scaffold")
    };
    block(stream(statements), result)
}

/// Whether a prop was consumed as a constructor argument.
fn is_consumed(node: &Node, spec: &CompSpec, prop_name: &str) -> bool {
    match spec.ctor {
        CtorKind::Keyed => prop_name == "key" || prop_name == "id",
        CtorKind::ScrollKeyed => prop_name == "id",
        CtorKind::ImageCover => prop_name == "width" || prop_name == "height",
        _ => {
            let _ = node;
            false
        }
    }
}

/// Emits `let mut __ui_builder = <ctor>;` into statements.
fn construct(
    node: &Node,
    spec: &CompSpec,
    ctx: Option<&TokenStream>,
    errors: &mut Vec<Diag>,
    statements: &mut Vec<TokenTree>,
    builder: &Ident,
) {
    let span = node.name_span;
    let mut ctor: Vec<TokenTree> = Vec::new();
    match spec.ctor {
        CtorKind::Zero => {
            if !node.args.is_empty() {
                errors.push(diag(
                    format!("{} takes no positional arguments", node.name),
                    node.args_span.unwrap_or(span),
                ));
            }
            ctor.extend(kairux_path(&["widgets", &node.name], span));
            ctor.extend(colon2(span));
            ctor.push(ident("new", span));
            ctor.push(group(Delimiter::Parenthesis, TokenStream::new()));
        }
        CtorKind::Label => {
            if node.args.len() != 1 {
                errors.push(diag(
                    format!(
                        "{} expects exactly one positional argument (its label/value), found {}",
                        node.name,
                        node.args.len()
                    ),
                    node.args_span.unwrap_or(span),
                ));
            }
            ctor.extend(kairux_path(&["widgets", &node.name], span));
            ctor.extend(colon2(span));
            ctor.push(ident("new", span));
            let arg = node.args.first().cloned().unwrap_or_default();
            ctor.push(group(Delimiter::Parenthesis, arg));
        }
        CtorKind::PixelsArg => {
            if node.args.len() != 1 {
                errors.push(diag(
                    format!(
                        "{} expects exactly one positional argument (pixels), found {}",
                        node.name,
                        node.args.len()
                    ),
                    node.args_span.unwrap_or(span),
                ));
            }
            ctor.extend(kairux_path(&["widgets", &node.name], span));
            ctor.extend(colon2(span));
            ctor.push(ident("new", span));
            let arg = node.args.first().cloned().unwrap_or_default();
            match transform_whole_px(&arg, span) {
                Ok(ts) => ctor.push(group(Delimiter::Parenthesis, ts)),
                Err(d) => {
                    errors.push(d);
                    ctor.push(group(Delimiter::Parenthesis, TokenStream::new()));
                }
            }
        }
        CtorKind::SingleChildCtor => {
            let child_expr = single_ctor_child(node, ctx, errors);
            ctor.extend(kairux_path(&["widgets", &node.name], span));
            ctor.extend(colon2(span));
            ctor.push(ident("new", span));
            ctor.push(group(Delimiter::Parenthesis, child_expr));
        }
        CtorKind::Keyed => {
            let (key_ts, id_ts) = resolve_keyed_identity(node, errors);
            ctor.extend(kairux_path(&["widgets", &node.name], span));
            ctor.extend(colon2(span));
            ctor.push(ident("new", span));
            let mut inner = key_ts;
            inner.extend(std::iter::once(punct(',', span)));
            inner.extend(id_ts);
            ctor.push(group(Delimiter::Parenthesis, inner));
        }
        CtorKind::ScrollKeyed => {
            let id_ts = resolve_scroll_identity(node, errors);
            ctor.extend(kairux_path(&["widgets", &node.name], span));
            ctor.extend(colon2(span));
            ctor.push(ident("new", span));
            ctor.push(group(Delimiter::Parenthesis, id_ts));
        }
        CtorKind::MaterialZero => {
            if !node.args.is_empty() {
                errors.push(diag(
                    format!("{} takes no positional arguments", node.name),
                    node.args_span.unwrap_or(span),
                ));
            }
            ctor.extend(kairux_path(&["material", &node.name], span));
            ctor.extend(colon2(span));
            // `Scaffold::new(body)` stays the builder ctor;
            // the declarative shell starts empty and the
            // single child fills the body slot via `child`.
            ctor.push(ident("empty", span));
            ctor.push(group(Delimiter::Parenthesis, TokenStream::new()));
        }
        CtorKind::ImageCover => {
            if node.args.len() != 1 {
                errors.push(diag(
                    format!(
                        "Image expects exactly one positional argument (the RgbImage), found {}",
                        node.args.len()
                    ),
                    node.args_span.unwrap_or(span),
                ));
            }
            let arg = node.args.first().cloned().unwrap_or_default();
            let width = image_dim(node, "width", errors);
            let height = image_dim(node, "height", errors);
            let mut inner: Vec<TokenTree> = vec![group(Delimiter::Parenthesis, arg)];
            inner.push(punct('.', span));
            inner.push(ident("cover", span));
            let mut args = width;
            args.extend(std::iter::once(punct(',', span)));
            args.extend(height);
            inner.push(group(Delimiter::Parenthesis, args));
            ctor.extend(inner);
        }
    }

    let mut stmt = match spec.ctor {
        CtorKind::ImageCover => allow_cast(),
        _ => Vec::new(),
    };
    stmt.extend([
        ident("let", Span::mixed_site()),
        ident("mut", Span::mixed_site()),
        TokenTree::Ident(builder.clone()),
        punct('=', Span::mixed_site()),
    ]);
    stmt.extend(ctor);
    stmt.push(punct(';', Span::mixed_site()));
    statements.extend(stmt);
}

fn image_dim(node: &Node, name: &str, errors: &mut Vec<Diag>) -> TokenStream {
    match node.prop(name) {
        Some(prop) => match transform_whole_px(&prop.values[0], prop.value_span) {
            Ok(ts) => ts,
            Err(d) => {
                errors.push(d);
                TokenStream::new()
            }
        },
        None => {
            errors.push(diag(
                "Image requires both `width:` and `height:` properties".to_string(),
                node.name_span,
            ));
            TokenStream::new()
        }
    }
}

fn resolve_keyed_identity(node: &Node, errors: &mut Vec<Diag>) -> (TokenStream, TokenStream) {
    let key_prop = node.prop("key");
    let id_prop = node.prop("id");
    match (node.args.len(), key_prop, id_prop) {
        (2, None, None) => (node.args[0].clone(), node.args[1].clone()),
        (0, Some(k), Some(i)) => (k.values[0].clone(), i.values[0].clone()),
        (0, None, None) => {
            errors.push(diag(
                format!(
                    "{} requires identity: pass (key, id) arguments or `key:`/`id:` properties",
                    node.name
                ),
                node.name_span,
            ));
            (TokenStream::new(), TokenStream::new())
        }
        _ => {
            errors.push(diag(
                format!(
                    "{} identity is ambiguous: use (key, id) arguments XOR key:/id: properties",
                    node.name
                ),
                node.name_span,
            ));
            (TokenStream::new(), TokenStream::new())
        }
    }
}

fn resolve_scroll_identity(node: &Node, errors: &mut Vec<Diag>) -> TokenStream {
    match (node.args.len(), node.prop("id")) {
        (1, None) => node.args[0].clone(),
        (0, Some(p)) => p.values[0].clone(),
        _ => {
            errors.push(diag(
                format!(
                    "{} requires a scroll id: one positional argument or an `id:` property",
                    node.name
                ),
                node.name_span,
            ));
            TokenStream::new()
        }
    }
}

fn single_ctor_child(
    node: &Node,
    ctx: Option<&TokenStream>,
    errors: &mut Vec<Diag>,
) -> TokenStream {
    match (node.args.len(), node.children.len()) {
        (1, 0) => expand_slot(&node.args[0], ctx, errors, None),
        (0, 1) => match &node.children[0] {
            Child::Node(child) => expand_node(child, ctx, errors),
            _ => {
                errors.push(diag(
                    format!(
                        "{} takes exactly one child component (control flow is not supported here)",
                        node.name
                    ),
                    node.name_span,
                ));
                empty_block()
            }
        },
        _ => {
            errors.push(diag(
                format!(
                    "{} requires exactly one child (positional argument or a single child in braces)",
                    node.name
                ),
                node.name_span,
            ));
            empty_block()
        }
    }
}

fn apply_child(
    builder: &Ident,
    child_expr: TokenStream,
    ctx: Option<&TokenStream>,
    _errors: &mut Vec<Diag>,
) -> TokenStream {
    if let Some(ctx) = ctx {
        // Bind the child to a block-local first: passing
        // `child_ctx(&mut *ctx, <expr using &mut *ctx>)`
        // would hold two mutable reborrows of the context
        // across one call (E0499). Sequential statements
        // keep the source/build order (and therefore the
        // state-claim order) unchanged: the child `View`
        // is built exactly once, then inserted. `View` is
        // a `CtxWidget` identity, so `child_ctx` on it does
        // not re-run any build.
        let child_var = Ident::new("__ui_child", Span::mixed_site());
        let mut out: Vec<TokenTree> = vec![
            ident("let", Span::mixed_site()),
            TokenTree::Ident(child_var.clone()),
            punct('=', Span::mixed_site()),
        ];
        out.extend(child_expr);
        out.push(punct(';', Span::mixed_site()));
        out.push(TokenTree::Ident(builder.clone()));
        out.push(punct('=', Span::mixed_site()));
        out.push(TokenTree::Ident(builder.clone()));
        out.push(punct('.', Span::mixed_site()));
        out.push(ident("child_ctx", Span::mixed_site()));
        let mut args: Vec<TokenTree> = ctx_borrow(ctx).into_iter().collect();
        args.push(punct(',', Span::mixed_site()));
        args.push(TokenTree::Ident(child_var));
        out.push(group(Delimiter::Parenthesis, stream(args)));
        out.push(punct(';', Span::mixed_site()));
        stream(out)
    } else {
        let mut out: Vec<TokenTree> = vec![
            TokenTree::Ident(builder.clone()),
            punct('=', Span::mixed_site()),
            TokenTree::Ident(builder.clone()),
            punct('.', Span::mixed_site()),
            ident("child", Span::mixed_site()),
            group(Delimiter::Parenthesis, child_expr),
        ];
        out.push(punct(';', Span::mixed_site()));
        stream(out)
    }
}

fn expand_child_stmt(
    builder: &Ident,
    child: &Child,
    ctx: Option<&TokenStream>,
    errors: &mut Vec<Diag>,
) -> TokenStream {
    match child {
        Child::Node(node) => {
            let expr = expand_node(node, ctx, errors);
            apply_child(builder, expr, ctx, errors)
        }
        Child::If {
            cond,
            then_body,
            else_body,
            ..
        } => {
            let mut out: Vec<TokenTree> = vec![
                ident("if", Span::mixed_site()),
                group(Delimiter::Parenthesis, cond.clone()),
            ];
            let mut then_stmts = TokenStream::new();
            for c in then_body {
                then_stmts.extend(expand_child_stmt(builder, c, ctx, errors));
            }
            out.push(group(Delimiter::Brace, then_stmts));
            if let Some(else_body) = else_body {
                out.push(ident("else", Span::mixed_site()));
                let mut else_stmts = TokenStream::new();
                for c in else_body {
                    else_stmts.extend(expand_child_stmt(builder, c, ctx, errors));
                }
                out.push(group(Delimiter::Brace, else_stmts));
            }
            stream(out)
        }
        Child::For {
            pattern,
            iter,
            body,
            ..
        } => {
            let mut out: Vec<TokenTree> = vec![ident("for", Span::mixed_site())];
            out.extend(pattern.clone());
            out.push(ident("in", Span::mixed_site()));
            out.extend(iter.clone());
            let mut body_stmts = TokenStream::new();
            for c in body {
                body_stmts.extend(expand_child_stmt(builder, c, ctx, errors));
            }
            out.push(group(Delimiter::Brace, body_stmts));
            stream(out)
        }
    }
}

/// Generic expansion for unregistered (custom) components:
/// constructor expression as written, props as setter
/// calls, children via child/child_ctx, build dispatch by
/// form. rustc validates the contract the macro cannot know.
fn expand_generic(node: &Node, ctx: Option<&TokenStream>, errors: &mut Vec<Diag>) -> TokenStream {
    for prop in &node.props {
        if prop.name == "on_click" && is_closure_start(&prop.values[0]) {
            errors.push(diag(
                "custom components must expose their own typed callback setter",
                prop.value_span,
            ));
        }
    }
    let builder = builder_temp();
    let mut statements: Vec<TokenTree> = Vec::new();
    // Constructor convention for custom components
    // (ADR-001/UI spec §11): PascalCase names construct
    // via `Name::new(args)`; lowercase paths are called
    // directly (functions returning a builder or a View —
    // `View` itself satisfies both build paths).
    let mut ctor: Vec<TokenTree> = node.path.clone();
    if node
        .name
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_uppercase())
    {
        ctor.extend(colon2(node.name_span));
        ctor.push(ident("new", node.name_span));
    }
    ctor.push(group(
        Delimiter::Parenthesis,
        join_commas(&node.args, node.name_span),
    ));
    statements.extend([
        ident("let", Span::mixed_site()),
        ident("mut", Span::mixed_site()),
        TokenTree::Ident(builder.clone()),
        punct('=', Span::mixed_site()),
    ]);
    statements.extend(ctor);
    statements.push(punct(';', Span::mixed_site()));

    for prop in &node.props {
        let stmt = call_chain(
            builder.clone(),
            vec![(
                prop.name.as_str(),
                join_commas(&prop.values, prop.value_span),
            )],
            prop.value_span,
        );
        statements.extend(stmt);
        statements.push(punct(';', Span::mixed_site()));
    }
    for child in &node.children {
        statements.extend(expand_child_stmt(&builder, child, ctx, errors));
    }
    block(stream(statements), finish(builder, ctx, false))
}

/// `<builder>.<setter>(<args>)` chained assignment statement
/// (without trailing `;` — caller adds it via push_stmt paths
/// that need it; here the assignment form is emitted).
fn call_chain(builder: Ident, calls: Vec<(&str, TokenStream)>, span: Span) -> TokenStream {
    let mut out: Vec<TokenTree> = vec![
        TokenTree::Ident(builder.clone()),
        punct('=', span),
        TokenTree::Ident(builder),
    ];
    for (setter, args) in calls {
        out.push(punct('.', span));
        out.push(ident(setter, span));
        out.push(group(Delimiter::Parenthesis, args));
    }
    stream(out)
}

/// `#[allow(clippy::unnecessary_cast)]` for a statement. The macro cannot see types: the cast is needless wherever the
/// value already has the target type, and clippy would report it
/// in the code of the app.
fn allow_cast() -> Vec<TokenTree> {
    let span = Span::mixed_site();
    let mut lint = vec![ident("clippy", span)];
    lint.extend(colon2(span));
    lint.push(ident("unnecessary_cast", span));
    vec![
        punct('#', span),
        group(
            Delimiter::Bracket,
            stream(vec![
                ident("allow", span),
                group(Delimiter::Parenthesis, stream(lint)),
            ]),
        ),
    ]
}

/// A setter call whose arguments may carry a numeric cast.
fn casting_call(call: TokenStream) -> TokenStream {
    let span = Span::mixed_site();
    let mut body: Vec<TokenTree> = call.into_iter().collect();
    body.push(punct(';', span));
    let mut out = allow_cast();
    out.push(group(Delimiter::Brace, stream(body)));
    stream(out)
}

fn is_closure_start(value: &TokenStream) -> bool {
    let mut trees = value.clone().into_iter();
    match trees.next() {
        Some(TokenTree::Punct(p)) if p.as_char() == '|' => true,
        Some(TokenTree::Ident(id)) => {
            id.to_string() == "move"
                && matches!(trees.next(), Some(TokenTree::Punct(p)) if p.as_char() == '|')
        }
        _ => false,
    }
}

fn is_true_literal(value: &TokenStream) -> bool {
    let mut trees = value.clone().into_iter();
    matches!(trees.next(), Some(TokenTree::Ident(id)) if id.to_string() == "true")
        && trees.next().is_none()
}

fn is_false_literal(value: &TokenStream) -> bool {
    let mut trees = value.clone().into_iter();
    matches!(trees.next(), Some(TokenTree::Ident(id)) if id.to_string() == "false")
        && trees.next().is_none()
}

fn transform_length(value: &TokenStream, span: Span) -> Result<TokenStream, Diag> {
    let trees: Vec<TokenTree> = value.clone().into_iter().collect();
    if trees.len() == 1
        && let TokenTree::Ident(id) = &trees[0]
    {
        match id.to_string().as_str() {
            "Fill" => {
                let mut p = kairux_path(&["Length"], span);
                p.extend(colon2(span));
                p.push(ident("Fill", span));
                return Ok(stream(p));
            }
            "Auto" => {
                let mut p = kairux_path(&["Length"], span);
                p.extend(colon2(span));
                p.push(ident("Auto", span));
                return Ok(stream(p));
            }
            _ => {}
        }
    }
    if matches!(&trees[0], TokenTree::Punct(p) if p.as_char() == '-') {
        return Err(diag(
            "negative length literals are not allowed in ui! (use a non-negative value)",
            span_of(&trees[0]),
        ));
    }
    if trees.len() == 2
        && let TokenTree::Ident(id) = &trees[0]
        && id.to_string() == "Percent"
        && let TokenTree::Group(g) = &trees[1]
        && g.delimiter() == Delimiter::Parenthesis
    {
        // Percent(v) in ui! means v percent (0..100);
        // the engine fraction is 0..1 (ADR-L1).
        let mut inner: Vec<TokenTree> = g.stream().into_iter().collect();
        inner.push(punct('/', span));
        inner.push(literal_f32(100.0, span));
        let mut out = kairux_path(&["Length"], span);
        out.extend(colon2(span));
        out.push(ident("percent", span));
        out.push(group(Delimiter::Parenthesis, stream(inner)));
        return Ok(stream(out));
    }
    Ok(value.clone())
}

fn transform_whole_px(value: &TokenStream, span: Span) -> Result<TokenStream, Diag> {
    let trees: Vec<TokenTree> = value.clone().into_iter().collect();
    if let Some(first) = trees.first()
        && matches!(first, TokenTree::Punct(p) if p.as_char() == '-')
    {
        return Err(diag(
            "negative literals are not allowed for whole-pixel properties in ui!",
            span_of(first),
        ));
    }
    if trees.len() == 1
        && let TokenTree::Literal(lit) = &trees[0]
        && is_integer_literal(&lit.to_string())
    {
        // Unsuffixed integer literals adopt `usize`
        // by inference; casting them is a clippy
        // `unnecessary_cast`. Float literals keep the cast.
        return Ok(value.clone());
    }
    let mut inner: Vec<TokenTree> = trees;
    inner.push(ident("as", span));
    inner.push(ident("usize", span));
    Ok(stream(vec![group(Delimiter::Parenthesis, stream(inner))]))
}

fn transform_as_f32(value: &TokenStream, span: Span) -> TokenStream {
    let trees: Vec<TokenTree> = value.clone().into_iter().collect();
    if trees.len() == 1
        && let TokenTree::Literal(lit) = &trees[0]
    {
        let text = lit.to_string();
        if is_float_literal(&text) && !text.ends_with("f64") {
            // Float literals already adopt `f32`; casting
            // them is a clippy `unnecessary_cast`.
            return value.clone();
        }
        if is_integer_literal(&text) && !text.ends_with(|c: char| c.is_ascii_alphabetic()) {
            // Unsuffixed integer literal: emit it already
            // suffixed (`24` -> `24_f32`) — the form
            // clippy itself suggests, with no cast.
            if let Ok(ts) = format!("{text}_f32").parse::<TokenStream>() {
                return ts;
            }
        }
    }
    let mut inner = trees;
    inner.push(ident("as", span));
    inner.push(ident("f32", span));
    stream(vec![group(Delimiter::Parenthesis, stream(inner))])
}

fn is_integer_literal(text: &str) -> bool {
    let digits = [
        "usize", "isize", "u128", "i128", "u64", "i64", "u32", "i32", "u16", "i16", "u8", "i8",
    ]
    .iter()
    .find_map(|suffix| text.strip_suffix(suffix))
    .unwrap_or(text);
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit() || b == b'_')
}

fn is_float_literal(text: &str) -> bool {
    let body = ["f32", "f64"]
        .iter()
        .find_map(|suffix| text.strip_suffix(suffix))
        .unwrap_or(text);
    body.contains('.') || body.contains('e') || body.contains('E')
}

fn span_of(tt: &TokenTree) -> Span {
    tt.span()
}
