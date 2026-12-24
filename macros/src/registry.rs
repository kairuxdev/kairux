//! Component contract registry for `ui!` expansion.
//!
//! Each entry mirrors the *real* builder contract of the
//! corresponding widget (verified against `lib/src/widgets`
//! at M02): constructor shape, whether it needs a
//! `BuildContext`, which children it accepts, and its
//! property table. Unknown components fall back to the
//! generic path (constructor expression + setter calls +
//! `build`/`build_with_context`), letting rustc validate
//! custom contracts the macro cannot know.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CtorKind {
    /// `Name::new()` — no positional arguments.
    Zero,
    /// `Name::new(arg)` — one positional argument (label/value).
    Label,
    /// `Name::new((arg as usize))` — Padding's pixel count.
    PixelsArg,
    /// `Name::new(child)` where the child comes from the
    /// children block (exactly one) or a positional arg.
    SingleChildCtor,
    /// `Name::new(key, id)` — identity from two positional
    /// args or `key:`/`id:` props (required, ADR-002).
    Keyed,
    /// `Name::new(scroll_id)` — positional or `id:` prop.
    ScrollKeyed,
    /// `(arg).cover(width, height)` — Image special case.
    ImageCover,
    /// `Name::new()` in its non-widget home module
    /// (`Scaffold` lives in `material`, not `widgets`).
    MaterialZero,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ChildrenKind {
    None,
    Many,
    SingleSetter,
    SingleCtor,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PropKind {
    /// Passed through verbatim to the setter.
    Plain,
    /// Length-typed: Fill/Auto/Percent(v) keywords and
    /// numeric literals transform per ADR-L1 (Percent in
    /// ui! is 0..100, converted to a 0..1 fraction).
    LengthProp,
    /// Whole logical px: emits `(value as usize)`;
    /// negative literals are a macro diagnostic.
    WholePx,
    /// Content slot: a component written as in a children
    /// block (`Text("hi")`, `AppBar { ... }`) expands to its
    /// builder; any other value passes through verbatim.
    Slot,
    /// Argless setter; the value must be a `true`/`false`
    /// literal (`true` emits the call, `false` emits nothing).
    Flag,
    /// Float-typed: emits `(value as f32)` so whole numbers
    /// (`size: 24`) and fractions (`size: 24.5`) both work.
    AsF32,
}

#[derive(Clone, Copy, Debug)]
pub struct PropSpec {
    pub name: &'static str,
    /// Rust setter method name (usually == name).
    pub setter: &'static str,
    pub kind: PropKind,
    pub arity: usize,
}

const fn p(name: &'static str) -> PropSpec {
    PropSpec {
        name,
        setter: name,
        kind: PropKind::Plain,
        arity: 1,
    }
}
const fn slot(name: &'static str) -> PropSpec {
    PropSpec {
        name,
        setter: name,
        kind: PropKind::Slot,
        arity: 1,
    }
}
const fn len(name: &'static str) -> PropSpec {
    PropSpec {
        name,
        setter: name,
        kind: PropKind::LengthProp,
        arity: 1,
    }
}
const fn px(name: &'static str) -> PropSpec {
    PropSpec {
        name,
        setter: name,
        kind: PropKind::WholePx,
        arity: 1,
    }
}
const fn f32p(name: &'static str) -> PropSpec {
    PropSpec {
        name,
        setter: name,
        kind: PropKind::AsF32,
        arity: 1,
    }
}
const fn flag(name: &'static str) -> PropSpec {
    PropSpec {
        name,
        setter: name,
        kind: PropKind::Flag,
        arity: 1,
    }
}
const fn plain2(name: &'static str) -> PropSpec {
    PropSpec {
        name,
        setter: name,
        kind: PropKind::Plain,
        arity: 2,
    }
}

/// Modifiers every `box_modifiers!` builder exposes.
const BOX_PROPS: &[PropSpec] = &[
    p("background"),
    plain2("gradient"),
    p("outline"),
    p("elevation"),
    PropSpec {
        name: "pressed_overlay",
        setter: "pressed_overlay",
        kind: PropKind::Plain,
        arity: 2,
    },
    px("rounded"),
    px("padding"),
    p("flex"),
    p("overflow"),
    flag("stretch"),
    px("content_max_width"),
    px("min_width"),
    px("min_height"),
    p("opacity"),
    p("blur"),
    p("backdrop_blur"),
    p("blend_mode"),
    PropSpec {
        name: "drop_shadow",
        setter: "drop_shadow",
        kind: PropKind::Plain,
        arity: 4,
    },
];

const STACK_PROPS: &[PropSpec] = &[
    px("spacing"),
    px("gap"),
    p("main_alignment"),
    p("cross_alignment"),
];

pub struct CompSpec {
    pub ctor: CtorKind,
    pub stateful: bool,
    pub children: ChildrenKind,
    pub props: Vec<PropSpec>,
}

fn spec(
    ctor: CtorKind,
    stateful: bool,
    children: ChildrenKind,
    mut props: Vec<PropSpec>,
) -> CompSpec {
    props.extend(BOX_PROPS.iter().copied());
    CompSpec {
        ctor,
        stateful,
        children,
        props,
    }
}

fn stack_spec(ctor: CtorKind, children: ChildrenKind) -> CompSpec {
    let mut props = STACK_PROPS.to_vec();
    props.extend(BOX_PROPS.iter().copied());
    CompSpec {
        ctor,
        stateful: false,
        children,
        props,
    }
}

/// Registry lookup by last path segment. `None` = generic
/// fallback (custom components, functions returning View).
pub fn spec_for(name: &str) -> Option<CompSpec> {
    let s = match name {
        "Column" | "Row" => stack_spec(CtorKind::Zero, ChildrenKind::Many),
        "Wrap" => stack_spec(CtorKind::Zero, ChildrenKind::Many),
        "Stack" => spec(CtorKind::Zero, false, ChildrenKind::Many, vec![]),
        "Container" => spec(
            CtorKind::Zero,
            false,
            ChildrenKind::SingleSetter,
            vec![
                len("width"),
                len("height"),
                PropSpec {
                    name: "size",
                    setter: "size",
                    kind: PropKind::LengthProp,
                    arity: 2,
                },
            ],
        ),
        "SizedBox" => spec(
            CtorKind::Zero,
            false,
            ChildrenKind::SingleSetter,
            vec![
                px("width"),
                px("height"),
                PropSpec {
                    name: "size",
                    setter: "size",
                    kind: PropKind::WholePx,
                    arity: 2,
                },
            ],
        ),
        "Card" => spec(CtorKind::Zero, false, ChildrenKind::SingleSetter, vec![]),
        "Spacer" => spec(CtorKind::Zero, false, ChildrenKind::None, vec![]),
        "Divider" => spec(
            CtorKind::Zero,
            false,
            ChildrenKind::None,
            vec![px("thickness"), p("color"), px("margin")],
        ),
        "Text" => CompSpec {
            ctor: CtorKind::Label,
            stateful: false,
            children: ChildrenKind::None,
            props: vec![
                PropSpec {
                    name: "font_size",
                    setter: "size",
                    kind: PropKind::AsF32,
                    arity: 1,
                },
                f32p("size"),
                p("weight"),
                p("color"),
                p("style"),
                p("font_family"),
                p("font_style"),
                p("font_width"),
                p("wrap"),
                p("align"),
                f32p("letter_spacing"),
                f32p("line_height"),
                flag("heading"),
            ],
        },
        "Button" => spec(
            CtorKind::Label,
            false,
            ChildrenKind::SingleSetter,
            vec![
                p("id"),
                p("on_click"),
                p("callback"),
                p("enabled"),
                p("selected"),
                p("text_color"),
                p("text_style"),
                p("semantics_label"),
                p("cursor"),
                p("variant"),
                p("themed"),
                p("child"),
                p("leading"),
                p("trailing"),
            ],
        ),
        "Transform" => spec(
            CtorKind::Zero,
            false,
            ChildrenKind::SingleSetter,
            vec![
                p("rotation"),
                p("scale"),
                p("scale_xy"),
                p("translation"),
                p("skew"),
                p("origin"),
                p("matrix"),
            ],
        ),
        "Padding" => spec(
            CtorKind::PixelsArg,
            false,
            ChildrenKind::SingleSetter,
            vec![],
        ),
        "Align" => spec(
            CtorKind::SingleChildCtor,
            false,
            ChildrenKind::SingleCtor,
            vec![p("horizontal"), p("vertical")],
        ),
        "Center" => CompSpec {
            ctor: CtorKind::SingleChildCtor,
            stateful: false,
            children: ChildrenKind::SingleCtor,
            props: vec![],
        },
        "SafeArea" => spec(
            CtorKind::SingleChildCtor,
            false,
            ChildrenKind::SingleCtor,
            vec![
                p("top"),
                p("bottom"),
                p("left"),
                p("right"),
                p("vertical"),
                p("horizontal"),
                p("minimum"),
                px("minimum_all"),
                PropSpec {
                    name: "minimum_symmetric",
                    setter: "minimum_symmetric",
                    kind: PropKind::WholePx,
                    arity: 2,
                },
            ],
        ),
        "Expanded" => spec(
            CtorKind::SingleChildCtor,
            false,
            ChildrenKind::SingleCtor,
            vec![],
        ),
        "Flexible" => spec(
            CtorKind::SingleChildCtor,
            false,
            ChildrenKind::SingleCtor,
            vec![flag("loose"), flag("tight"), p("fit")],
        ),
        "Positioned" => CompSpec {
            ctor: CtorKind::SingleChildCtor,
            stateful: false,
            children: ChildrenKind::SingleCtor,
            props: vec![px("left"), px("top"), px("right"), px("bottom")],
        },
        "VerticalScroll" => spec(
            CtorKind::ScrollKeyed,
            false,
            ChildrenKind::SingleSetter,
            vec![],
        ),
        "ScrollView" => spec(
            CtorKind::ScrollKeyed,
            false,
            ChildrenKind::SingleSetter,
            vec![p("direction"), p("physics"), p("controller")],
        ),
        "TextField" => spec(
            CtorKind::Keyed,
            true,
            ChildrenKind::None,
            vec![
                p("initial"),
                p("placeholder"),
                p("enabled"),
                p("readonly"),
                p("label"),
                p("helper"),
                p("prefix"),
                p("suffix"),
                p("font_family"),
                p("text_color"),
                p("placeholder_color"),
                p("selection_color"),
                p("cursor_color"),
                p("semantics_label"),
                flag("themed"),
            ],
        ),
        "Checkbox" => spec(
            CtorKind::Keyed,
            true,
            ChildrenKind::None,
            vec![
                p("label"),
                p("initial"),
                p("enabled"),
                p("size"),
                flag("themed"),
            ],
        ),
        "Switch" => spec(
            CtorKind::Keyed,
            true,
            ChildrenKind::None,
            vec![p("label"), p("initial"), p("enabled"), flag("themed")],
        ),
        "Slider" => spec(
            CtorKind::Keyed,
            true,
            ChildrenKind::None,
            vec![
                plain2("range"),
                p("step"),
                p("initial"),
                p("enabled"),
                p("label"),
                p("semantics_label"),
                flag("themed"),
            ],
        ),
        "Image" => CompSpec {
            ctor: CtorKind::ImageCover,
            stateful: false,
            children: ChildrenKind::None,
            props: vec![
                px("width"),
                px("height"),
                p("opacity"),
                p("semantics_label"),
            ],
        },
        // Material frame (reusable screen shell): `body` is the main
        // content, `appbar` is the top bar, `background` is the fill color.
        // `title` is shorthand that sets the app bar's title text.
        "Scaffold" => CompSpec {
            ctor: CtorKind::MaterialZero,
            stateful: false,
            children: ChildrenKind::SingleSetter,
            props: vec![slot("title"), slot("body"), slot("appbar"), p("background")],
        },
        "AppBar" => spec(
            CtorKind::Zero,
            false,
            ChildrenKind::None,
            vec![
                slot("leading"),
                slot("title"),
                slot("trailing"),
                p("height"),
            ],
        ),
        _ => return None,
    };
    Some(s)
}

/// Whether `name(...)`/`name { ... }` in value position is a
/// component. Restricted to framework names, so Rust tuple
/// structs and struct literals of the application keep their
/// meaning (`Icon::new(..)` style calls always work).
pub fn is_value_component(name: &str) -> bool {
    matches!(name, "Icon" | "IconButton" | "Badge" | "Avatar" | "Chip") || spec_for(name).is_some()
}

/// Arity of a property for parser lookahead (1 for unknown).
pub fn prop_arity(component: &str, prop: &str) -> usize {
    spec_for(component)
        .and_then(|s| s.props.iter().find(|p| p.name == prop).map(|p| p.arity))
        .unwrap_or(1)
}
