# Declarative UI (`ui!`) — specification (M02 and M04.2)

Status: **implemented** in `kairux-macros` (std-only proc-macro,
no syn/quote/proc-macro2), re-exported as `kairux::ui` and through
the prelude. This document is the normative grammar/contract;
`component-contract.md` (ADR-001…007), `public-api-spec.md` §6–7 and
`layout-contract.md` (ADR-L1) remain in force where they overlap.

## 1. Canonical form (must compile and work exactly)

```rust
ui! {
    Column {
        spacing: 12.0,
        padding: 16.0,
        Text("Welcome") { font_size: 28.0 }
        Button("Start") { on_click: START }
    }
}
```

Components are PascalCase paths, properties are snake_case
`name: value`, children follow one another without separators,
trailing commas are allowed, and there is no manual `.build()`
inside a declaration (the expansion builds). The sketch above is
exercised end-to-end by `tests/ui_macro.rs`
(`canonical_sketch_compiles_and_routes_clicks`).

## 2. The two forms

| Form | Use | Expansion finish |
|---|---|---|
| `ui! { … }` | Pure subtrees (no stateful/context widgets) | `.build()` (inherent/`Widget`) |
| `ui!(ctx_expr; …)` | Anything inside `build_with_context`, required when a stateful component appears | `::kairux::CtxWidget::build_with_context(builder, &mut *ctx_expr)` (fully qualified: the method name also exists on `Widget`, so dot syntax is ambiguous, E0034) |

`ctx_expr` is an explicit variable/field path written by the user;
the macro never assumes a variable literally named `ctx` and never
fabricates a `BuildContext`. It is reborrowed (`&mut *ctx_expr`) at
each sequential use, never held across a child expression (a child
is first bound to a block-local `View`, then inserted with
`child_ctx(ctx, view)`; `View` is a `CtxWidget` identity, so no
build runs twice and state-claim order equals source order).

Inside the `kairux` crate itself the generated `::kairux::…` paths
resolve via `extern crate self as kairux;` in `lib.rs`.

## 3. Grammar

```text
Ui       := [CtxExpr ';'] Root
Root     := Node | If
Node     := Path ['(' Args ')'] ['{' Body '}']
Body     := (Prop | Child)*
Prop     := snake_ident ':' Value (',' | lookahead-end)
Child    := Node
          | 'if' Expr Block ['else' (Block | If)]
          | 'for' Pattern 'in' Expr Block
Value    := Rust tokens (group nesting preserved)
```

- Expressions are preserved as token slices with their original
  spans; nothing is stringified and reparsed. Calls, closures,
  macros, nested structs and blocks inside groups work as-is.
- A property value ends at a top-level comma, or (last
  sub-expression of multi-arg setters aside) at a lookahead
  property/node/`if`/`for` start. Closure parameter pipes `|…|`
  inside a value are tracked so their commas do not split.
  Method calls and qualified paths are continuations of the
  value, never sibling starts (`PILL.mix(ACCENT, p)` stays one
  value), and a bare `if`/`else` expression may be a whole
  value (`color: if flag { A } else { B }`). Both were pinned
  by migrating the BrasaCine example (`tests/ui_macro.rs`).
- Multi-argument setters accept either bare comma-separated
  sub-values (`drop_shadow: c, v, s, sp`) or one parenthesized
  tuple (`range: (0.0, 100.0)`), which unwraps identically.
- Root must be exactly one component or one `if`/`else` whose
  branches each produce the root view. A root `for` is rejected.
- Properties inside `if`/`else`/`for` bodies are rejected (they
  would have no builder to apply to).
- Limitations (explicit): generic angle brackets in values are
  not tracked — wrap expressions containing top-level commas
  inside `<…>` in parentheses; struct literals in `if`/`for`
  conditions should be parenthesized.

## 4. Registered components

Expansion is driven by a per-component registry in
`kairux-macros` mirroring the real builder contracts (verified
against `lib/src/widgets`): constructor shape, setter table with
arity/kind, children kind, statefulness. Initially registered:
`Column`, `Row`, `Wrap`, `Stack`, `Container`, `SizedBox`, `Card`,
`Spacer`, `Divider`, `Text`, `Button`, `Padding`, `Align`,
`Center`, `SafeArea`, `Expanded`, `Flexible`, `Positioned`,
`VerticalScroll`, `TextField`, `Checkbox`, `Switch`, `Slider`,
`Image`, `Transform`, `ScrollView`, `Scaffold`, `AppBar`. No setter is invented: where a widget only exposes e.g.
`min_width(usize)` (whole px) or `Container::width(impl Into<Length>)`,
the registry says so and rustc enforces the rest.

Unknown property or duplicate property on a registered component
is a macro diagnostic listing the known properties (with the
property-name span). Wrong positional-arg counts, disallowed
children and missing identity are likewise diagnosed by the macro.

## 5. Literals (ADR-L1 policy)

- `Length` properties (`Container::width/height/size`): bare
  numeric literals pass through to `Into<Length>` (`Fixed`);
  `Fill`/`Auto` map to the keywords; `Percent(v)` in `ui!` is a
  percentage on the 0..100 scale and expands to
  `Length::percent(v / 100.0)` — so `Percent(80.0)` means 80%,
  never 80×. Negative literals are a macro error; non-finite or
  negative runtime values are sanitized by the `Length`
  constructors (documented engine behavior, not silent macro magic).
- Whole-pixel properties (`spacing`, `padding`, `SizedBox`
  dimensions, `min_width`, …): the value expands to
  `(value as usize)`; negative literals are a macro error.
- Slot properties (`Scaffold` `title`/`body`/`appbar`, `AppBar`
  `leading`/`title`/`trailing`) and the single positional child of
  `Center`, `Align`, `Expanded`, …: a value that is, as a whole, one
  registered component (or `Icon`, `IconButton`, `Badge`, `Avatar`,
  `Chip`) expands exactly like a child: `title: Text("Hi") { size: 20 }`.
  Any other value stays a Rust expression (`Badge::count(5)`,
  `Some(view)`, application types), and so does a full Rust struct
  literal (`..base` tail or `modifiers:` field).
- Flag properties (argless setters: `stretch`, `heading`,
  `loose`, `tight`, `themed` on some widgets): value must be a
  `true`/`false` literal; `true` emits the call, `false` emits
  nothing.
- Everything else passes through verbatim to the setter of the
  same name (or the registry's mapped setter, e.g.
  `Text.font_size` → `.size(..)`).

## 6. Identity (ADR-002)

Stateful components (`TextField`, `Checkbox`, `Switch`, `Slider`)
require explicit stable identity — `(key, id)` positional args or
`key:`/`id:` properties, but not both. `VerticalScroll` requires
its `ScrollId` (positional or `id:`). The macro never synthesizes
keys from position, addresses or randomness; collisions remain
the store's diagnosable concern. Component scopes are explicit
(`with_component`, `local_key`, ADR-006). Only callback event sites
derive from source spans. A `for` loop never establishes row identity.

## 7. Events (ADR-004, ADR-007)

Both pure and contextual forms accept a `ButtonId`:

```rust
ui! { Button("Save") { on_click: SAVE } } // SAVE: ButtonId const
```

It expands to the existing `Button::on_click(ButtonId)` setter and
rides the one dispatcher (`Application::on_click` or a
`bind_button` binding registered in Rust code).

With a mutable context, `on_click` also accepts direct `||` and
`move ||` closures. `callback:` accepts a zero-argument function item,
function pointer or compatible closure expression. Use only one of
`id`, `on_click` and `callback`. A bare path in `on_click` still means
an ID. See `tests/component_events.rs` and the builder doctest.

```rust
use kairux::prelude::*;
fn save() {}
fn actions(ctx: &mut BuildContext, save_state: Signal<u32>) -> View {
    ui!(ctx; Column {
        Button("Save") {
            on_click: move || { save_state.update(|value| *value += 1); }
        }
        Button("Commit") { callback: save }
    })
}
```

Both forms call `Button::callback(ctx, site, handler)` with a literal
derived from the property span. The runtime owns the boxed handler;
the compiler creates no state or route. Captures must meet
`FnMut() + Send + 'static`; use a block with a semicolon for expressions
that return a value. Async closures and event arguments are unsupported.
For repeated sites, use keyed components as in `gallery/reactive.rs`.
See `reactive-runtime-contract.md` for cleanup and panic behavior.

## 8. Control flow

`if`/`else` and `for pat in expr { … }` expand to ordinary Rust
statements accumulating children in source/build order; empty
iterations are fine. Single-child containers (`Container`,
`Card`, `SizedBox`, `Padding`, `VerticalScroll`, `Button`, …)
diagnose control-flow children — wrap them in a `Column`. 
`SingleChildCtor` widgets (`Align`, `Center`, `SafeArea`,
`Expanded`, `Flexible`, `Positioned`) take exactly one child from
braces or one positional arg and do not accept `if`/`for` there.
`VirtualList` is not registered and keeps its visible-window
contract untouched. Granular rebuilding is a runtime contract
(`ctx.retained`, §9), not macro state.

## 9. Custom components

No closed native-only list and no runtime registry. Unregistered
names expand generically and rustc validates the contract:

- PascalCase `Name(args) { … }` → `Name::new(args)`, then
  property setters, children via `child`/`child_ctx`, then
  `build`/`build_with_context`. The type must implement `Widget`
  (pure) or `CtxWidget` (context) — ADR-001.
- Lowercase path `name(args) {}` → `name(args)` called directly;
  it must return a builder/`View` (`View` itself satisfies both
  build paths).

`Transform` (M06.2) has a registry entry (`CtorKind::Zero`,
`SingleSetter` children; plain props `rotation`, `scale`,
`scale_xy`, `translation`, `skew`, `origin`, `matrix` passed
verbatim to the builder setters), so the target form compiles:

```rust
ui!(ctx;
    Transform {
        rotation: 0.45,
        scale: 1.2,
        origin: TransformOrigin::Center,
        Card { Text("Transformed content") {} }
    }
)
```

`GestureDetector` (M05.2) needs no registry entry: the generic
convention above expands it (`Name::new`, setters for `key:` and each
`on_*:` callback, `child`/`child_ctx`, then `build_with_context` in
the `ui!(ctx; …)` form), which is exactly the target experience in
`docs/modernization/gesture-contract.md`. Callback closures receive
`&GestureEvent`; the context form is required.

A `#[component]` attribute was evaluated in M04.3 and is **not**
implemented: it would only shorten syntax (ADR-008). Independently
rebuildable components use the runtime API instead — `ctx.retained`
with a repeatable factory, which may itself use `ui!(ctx; …)`:

```rust
use kairux::prelude::*;
pub fn counter(ctx: &mut BuildContext, name: &str) -> View {
    ctx.retained(name, |ctx| {
        let count = ctx.signal(&ctx.local_key("count"), || 0u32);
        let label = format!("Count: {}", ctx.observe(&count));
        ui!(ctx; Button(label) {
            on_click: move || count.update(|n| *n += 1)
        })
    })
}
```

This is the `BuildContext::retained` doctest. Ordinary components
keep rebuilding with their parent; only boundaries declared with
`retained` rebuild independently. The macro grammar is unchanged.

## 10. Diagnostics

Macro diagnostics (single `compile_error!` with the joined
messages, spanned at the offending token): syntax errors,
unknown/duplicate properties on known components, wrong argument
counts, disallowed children, missing/ambiguous identity, invalid
dimension literals, incomplete declarations, callbacks without context,
ambiguous button routing,
properties in control-flow bodies, and stateful components used
without the `ui!(ctx; …)` form. Native rustc errors (types,
ownership, lifetimes, unknown methods on custom components) are
preserved untouched. Stable Rust only; no `unsafe` in the macro
crate.

## 11. Hygiene, cost, equivalence

- Generated paths are crate-rooted (`::kairux::widgets::…`,
  `::kairux::Length`, `::kairux::CtxWidget`); helpers use
  mixed-site spans so user identifiers cannot collide. Using the
  macro through a renamed dependency (`kairux = { package = … }`
  under another name) is a documented limitation.
- Expansion is plain builder calls on a block-local builder: no
  interpreter or hidden state. `tests/ui_macro.rs`
  proves pixel-for-pixel equivalence with the builder forms
  (geometry, click routing, slider identity across rebuilds,
  claim order).
- Compile cost of the macro crate itself (this machine,
  `cargo build -p kairux-macros`, isolated target dir): ~0.8 s
  cold, ~0.2 s incremental rebuild — one dependency-free crate.
- Resource rules learned from the showcase apps (NIVORA):
  never cache a raster at a fixed logical size and stretch
  it — the CPU backend counts draws upscaled beyond 1.25x
  their source pixels (`FrameStats::image_upscale_warnings`,
  surfaced in Diagnostics); cache keyed by exact physical
  size (logical × density) or paint live vectors.
  Observe ticking telemetry inside `ctx.retained` regions,
  not at the root, and prefer `Signal::set` (it already
  suppresses notification when the value is unchanged);
  `update` always notifies. Tappable UI uses `Button`
  (semantics, focus, cursor and interaction diagnostics
  included); reserve `GestureDetector` for custom-canvas
  hit areas.
- Gallery validation: the Layout screen's Wrap and Flexible
  demos are migrated to `ui!`, and a dedicated M02 declarative
  section exercises Length, SafeArea, `if`/`for`,
  `VerticalScroll`, const-id routing and a stateful `Slider`
  through `ui!(ctx; …)` (`lib/src/gallery/layout.rs`).

## 12. Application declaration (`app!`)

`app!` (re-exported as `kairux::app` and through the prelude)
lifts the canonical `ui!(ctx; …)` form into a Flutter-style
entry declaration: startup settings, local build state and the
`home` root live in one block, and `Home<H>` implements
`Application` over the resulting closure — no second runtime,
state store or lifecycle.

```rust
use kairux::prelude::*;

pub fn app() -> impl Application {
    app! {
        title: "My App",
        theme: dark,
        let count = ctx.signal(&ctx.local_key("count"), || 0u32);
        let clicks = ctx.observe(&count);
        home: Scaffold {
            title: "My App"
            Column {
                spacing: 16
                padding: 24
                Text(format!("Clicks: {clicks}")) { size: 24 }
                Button("Incrementar") {
                    on_click: move || {
                        count.update(|value| *value += 1);
                    }
                }
            }
        }
    }
}
```

- Two levels, kept visually apart: **app configuration**
  (evaluated once, at declaration/startup) — `title: <expr>`
  (the initial window title; hosts apply it at creation, it
  is not hot-reactive), `theme: light | dark | system`
  (`Home::theme_mode`) or `theme: <expr>` (`Home::theme`),
  `locale: <expr>` (`Home::locale`, evaluated once at
  declaration: normalized BCP 47 (`es_co` -> `es-CO`),
  resolved explicit > host system locale > `en` fallback,
  and read in builds with `ctx.locale()` — the framework
  ships no dictionary format),
  `initial_binding: <expr>` (`Home::initial_binding`: a
  `Bindings` value such as `AppBindings`; optional — its
  `dependencies` run once with the runtime
  `ServiceRegistry` before the first build, and pages
  resolve services with `ctx.service::<T>()`; page-scoped
  `GetPage` bindings are the usual case, the app-scoped one
  is for eager globals such as auth or storage), and the
  routing root below — and **build locals** (evaluated on
  every build with the active `ctx`) — `let <binding>;`
  declarations only.
- Exactly one root (enforced by the macro parser, with
  compile-fail diagnostics): `home: <component>` compiled
  by the same `ui!(ctx; …)` parser/expander, or the
  route-table pair `initial_route: <expr>` + `pages:
  <expr>` (`initial_route:` without `pages:`, `pages:`
  without `initial_route:`, and `unknown_route:` without
  `pages:` are all parse errors). A trailing comma is
  allowed after either root.
- Theme precedence is explicit and deterministic:
  `light`/`dark` (or an explicit theme expression) always
  win; `system` follows the host-reported appearance and
  falls back to light when the host cannot report one
  (`ThemeMode::resolve`).
- Routing (the `initialRoute`/`getPages` roles) mirrors the
  GetX shape with the smallest surface: an app-owned
  `routes.rs` declares stable route-name constants, an
  `initial()` and a `pages()` table of `GetPage` entries
  (`name`, `page: |ctx, get| -> View`, optional page
  `binding`). `RouterHost` (generated by the macro for the
  `pages:` root) owns the name stack in a signal, builds
  the active page with its binding services scoped to that
  build, and hands pages a `Get` handle
  (`to_named`/`off_named`/`back`/`current_route`).
  Per-page bindings run once per stack entry and their
  services never leak into sibling pages. Route names are
  plain strings owned by the app; there is no global
  navigation state. The table is **dynamic**: `pages:` is
  an expression evaluated inside the `Home` closure on
  each build and resolved by name at runtime (not a
  compile-time enum/table); `unknown_route: <builder>`
  names the fallback page for unknown names (without it, a
  diagnostic text is rendered).
- Expansion is `::kairux::Home::new(move |ctx: &mut
  BuildContext| -> View { <let statements> ui!(ctx; <home>) })`
  plus `.title(..)` / `.theme_mode(..)` / `.theme(..)` /
  `.initial_binding(..)`. The
  closure parameter uses the call-site span so user bindings
  reference `ctx`.
- `Home` chains the remaining `AppConfig` builders (`size`,
  `scale`, `backend`), or wrap it with `App::new(app! { … })`;
  `run_app(app::app())` stays the canonical entry. Lifecycle
  hooks that `Home` does not model keep implementing
  `Application` directly.
- Diagnostics mirror `ui!`: missing root, duplicate
  `title:`/`theme:`/`locale:`/`initial_binding:`/`initial_route:`/`pages:`/`unknown_route:`,
  mutually exclusive `home:`/`pages:` roots, unpaired
  routing headers, unterminated `let`, unknown header tokens
  and all component diagnostics from `ui!`.
