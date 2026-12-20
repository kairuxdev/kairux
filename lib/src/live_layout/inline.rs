use std::fmt::Write;

use super::LiveLayout;
use crate::{View, material::MaterialTheme};

/// Declarative view embedded in Rust code with `live_view!`.
pub struct InlineView {
    region: &'static str,
    source: &'static str,
}

impl InlineView {
    #[doc(hidden)]
    pub const fn new(region: &'static str, source: &'static str) -> Self {
        Self { region, source }
    }

    pub fn build(&self, theme: &MaterialTheme, value: impl Fn(&str) -> Option<String>) -> View {
        let source = compile_inline(self.source).expect("live_view! syntax");
        LiveLayout::parse(&source)
            .expect("live_view! properties")
            .build(theme, value)
            .live_region(self.region)
    }
}

#[macro_export]
macro_rules! live_view {
    ($region:ident = $($view:tt)+) => {
        $crate::live_layout::InlineView::new(stringify!($region), stringify!($($view)+))
    };
}

/// Validates the Rust-like declarative syntax and returns its transport format.
pub fn compile_inline(source: &str) -> Result<String, String> {
    if source.len() > 64 * 1024 {
        return Err("la vista excede 64 KiB".into());
    }
    let mut parser = Parser {
        input: source,
        output: String::new(),
    };
    parser.widget(0)?;
    if !parser.input.trim().is_empty() {
        return Err("hay tokens después de la vista".into());
    }
    LiveLayout::parse(&parser.output)?;
    Ok(parser.output)
}

/// Detects edits confined to one or more inline regions in the same Rust file.
/// The surrounding Rust source and the region names must remain identical.
pub fn inline_changes(before: &str, after: &str) -> Result<Option<Vec<(String, String)>>, String> {
    let (before_code, before_views) = source_views(before)?;
    let (after_code, after_views) = source_views(after)?;
    if before_code != after_code || before_views.is_empty() {
        return Ok(None);
    }
    Ok(Some(
        after_views
            .into_iter()
            .filter(|(name, layout)| before_views.get(name) != Some(layout))
            .collect(),
    ))
}

fn source_views(
    source: &str,
) -> Result<(String, std::collections::BTreeMap<String, String>), String> {
    const MARKER: &str = "live_view!(";
    let mut input = source;
    let mut code = String::new();
    let mut views = std::collections::BTreeMap::new();
    while let Some((prefix, rest)) = input.split_once(MARKER) {
        code.push_str(prefix);
        code.push_str(MARKER);
        let mut parser = Parser {
            input: rest,
            output: String::new(),
        };
        let region = parser.word()?;
        parser.expect('=')?;
        parser.widget(0)?;
        parser.expect(')')?;
        LiveLayout::parse(&parser.output)?;
        if views.insert(region.to_owned(), parser.output).is_some() {
            return Err(format!("región duplicada en live_view!: {region}"));
        }
        code.push_str(region);
        code.push(')');
        input = parser.input;
    }
    code.push_str(input);
    Ok((code, views))
}

/// Validates edits inside `live_region("name", widgets)` calls.
pub fn rust_widget_changes(
    before: &str,
    after: &str,
) -> Result<Option<Vec<(String, String)>>, String> {
    let (before_code, before_views) = rust_regions(before)?;
    let (after_code, after_views) = rust_regions(after)?;
    if before_code != after_code || before_views.is_empty() {
        return Ok(None);
    }
    Ok(Some(
        after_views
            .into_iter()
            .filter(|(name, layout)| before_views.get(name) != Some(layout))
            .collect(),
    ))
}

/// Finds a changed widget expression feeding the app's single `Scaffold::new`.
pub fn scaffold_changes(
    before: &str,
    after: &str,
) -> Result<Option<Vec<(String, String)>>, String> {
    let Some((previous_code, previous_body)) = scaffold_body(before).unwrap_or(None) else {
        return Ok(None);
    };
    let Some((code, body)) = scaffold_body(after)? else {
        return Ok(None);
    };
    if previous_code != code {
        return Ok(None);
    }
    let region = crate::material::SCAFFOLD_BODY_REGION;
    Ok(Some(if previous_body == body {
        Vec::new()
    } else {
        vec![(region.into(), body)]
    }))
}

fn scaffold_body(source: &str) -> Result<Option<(String, String)>, String> {
    match scaffold_body_builder(source)? {
        Some(found) => Ok(Some(found)),
        None => scaffold_body_declarative(source),
    }
}

fn scaffold_body_builder(source: &str) -> Result<Option<(String, String)>, String> {
    const SCAFFOLD: &str = "Scaffold::new(";
    let Some((prefix, rest)) = source.split_once(SCAFFOLD) else {
        return Ok(None);
    };
    if rest.contains(SCAFFOLD) {
        return Ok(None);
    }

    // The body can be an inline expression or a preceding immutable local.
    let mut reference = Parser {
        input: rest,
        output: String::new(),
    };
    let argument = reference.word().ok();
    reference.take(',');
    let (body, is_local) = match argument.filter(|_| reference.take(')')) {
        Some(name) => {
            let Some(offset) = local_initializer(prefix, name) else {
                return Ok(None);
            };
            (&source[offset..], true)
        }
        None => (rest, false),
    };
    let mut parser = Parser {
        input: body,
        output: String::new(),
    };
    let widget = parser.rust_widget(0)?;
    let end = source.len() - parser.input.len();
    let start = source.len() - body.len();
    if !is_local {
        parser.take(',');
    }
    parser.expect(if is_local { ';' } else { ')' })?;
    let mut layout = String::new();
    widget.write_layout(&mut layout, 0);
    LiveLayout::parse(&layout)?;
    let mut unchanged = source[..start].to_owned();
    unchanged.push_str("<scaffold body>");
    unchanged.push_str(&source[end..]);
    Ok(Some((unchanged, layout)))
}

/// Declarative counterpart of the builder path: finds the
/// single `Scaffold { ... }` node of a `ui!`/`app!` source,
/// treats `title:`/`app_bar:`/`background:` props as header
/// (skipped) and its single child node as the body, then
/// translates that child with the same `RustWidget` subset
/// and contract as the builder path (placeholder source
/// comparison, layout validation). Anything outside the
/// subset yields `None` (before) or propagates `Err`
/// (after), exactly like the builder path.
fn scaffold_body_declarative(source: &str) -> Result<Option<(String, String)>, String> {
    let mut starts = Vec::new();
    for (index, _) in source.match_indices("Scaffold") {
        let prev_ok = source[..index]
            .chars()
            .last()
            .is_none_or(|c| !(c.is_ascii_alphanumeric() || c == '_' || c == ':'));
        let next = source[index + "Scaffold".len()..].trim_start();
        if prev_ok && next.starts_with('{') {
            starts.push(index);
        }
    }
    if starts.len() != 1 {
        return Ok(None);
    }
    let start = starts[0];
    let mut parser = Parser {
        input: &source[start + "Scaffold".len()..],
        output: String::new(),
    };
    parser.expect('{')?;
    let mut found: Option<(RustWidget, usize, usize)> = None;
    loop {
        parser.skip_space();
        if parser.take('}') {
            break;
        }
        if parser.at_prop_start() {
            parser.word()?;
            parser.expect(':')?;
            parser.skip_balanced_value();
            continue;
        }
        if parser.at_child_start() {
            if found.is_some() {
                return Ok(None);
            }
            let body_start = source.len() - parser.input.len();
            let widget = parser.rust_widget_ui(0, source)?;
            let body_end = source.len() - parser.input.len();
            found = Some((widget, body_start, body_end));
            continue;
        }
        return Ok(None);
    }
    let Some((widget, body_start, body_end)) = found else {
        return Ok(None);
    };
    let mut layout = String::new();
    widget.write_layout(&mut layout, 0);
    LiveLayout::parse(&layout)?;
    let mut unchanged = source[..body_start].to_owned();
    unchanged.push_str("<scaffold body>");
    unchanged.push_str(&source[body_end..]);
    Ok(Some((unchanged, layout)))
}

/// Resolves `const NAME: ButtonId = ButtonId(N);` declarations
/// by source scan (the declarative `on_click: NAME` form).
fn const_button_id(source: &str, name: &str) -> Option<u64> {
    let needle = format!("const {name}");
    let (index, _) = source.match_indices(&needle).next()?;
    let rest = &source[index + needle.len()..];
    let call = rest.find("ButtonId(")? + "ButtonId(".len();
    let digits: String = rest[call..]
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits.parse().ok()
}

fn local_initializer(prefix: &str, name: &str) -> Option<usize> {
    let (index, _) = prefix.rmatch_indices("let ").find(|(index, _)| {
        let line_prefix = prefix[..*index].rsplit('\n').next().unwrap_or("");
        if !line_prefix.trim().is_empty() {
            return false;
        }
        let mut parser = Parser {
            input: &prefix[index + 4..],
            output: String::new(),
        };
        parser.word().is_ok_and(|word| word == name) && parser.take('=')
    })?;
    let (_, expression) = prefix[index + 4..].split_once('=')?;
    Some(prefix.len() - expression.len())
}

fn rust_regions(
    source: &str,
) -> Result<(String, std::collections::BTreeMap<String, String>), String> {
    const MARKER: &str = "live_region(";
    let mut input = source;
    let mut code = String::new();
    let mut views = std::collections::BTreeMap::new();
    while let Some((prefix, rest)) = input.split_once(MARKER) {
        code.push_str(prefix);
        code.push_str(MARKER);
        let mut parser = Parser {
            input: rest,
            output: String::new(),
        };
        let region = parser.literal()?;
        if !region
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        {
            return Err("nombre inválido en live_region".into());
        }
        parser.expect(',')?;
        let widget = parser.rust_widget(0)?;
        parser.take(',');
        parser.expect(')')?;
        let mut layout = String::new();
        widget.write_layout(&mut layout, 0);
        LiveLayout::parse(&layout)?;
        if views.insert(region.clone(), layout).is_some() {
            return Err(format!("región duplicada en live_region: {region}"));
        }
        code.push_str(&region);
        code.push(')');
        input = parser.input;
    }
    code.push_str(input);
    Ok((code, views))
}

enum RustWidget {
    Stack(&'static str, usize, Vec<Self>),
    Center(Box<Self>),
    Container(String, usize, usize, Option<Box<Self>>),
    Text(&'static str, String, String),
    Button(u64, String, String),
}

impl RustWidget {
    fn write_layout(&self, output: &mut String, depth: usize) {
        output.extend(std::iter::repeat_n(' ', depth * 2));
        match self {
            Self::Stack(axis, gap, children) => {
                writeln!(output, "{axis} {gap}").unwrap();
                for child in children {
                    child.write_layout(output, depth + 1);
                }
            }
            Self::Center(child) => {
                output.push_str("center\n");
                child.write_layout(output, depth + 1);
            }
            Self::Container(color, padding, radius, child) => {
                writeln!(output, "panel {color} {padding} {radius}").unwrap();
                if let Some(child) = child {
                    child.write_layout(output, depth + 1);
                } else {
                    output.extend(std::iter::repeat_n(' ', (depth + 1) * 2));
                    output.push_str("column 0\n");
                }
            }
            Self::Text(kind, color, text) => writeln!(output, "{kind} {color} {text}").unwrap(),
            Self::Button(id, color, label) => {
                writeln!(output, "button {id} {color} {label}").unwrap()
            }
        }
    }
}

struct Parser<'a> {
    input: &'a str,
    output: String,
}

impl<'a> Parser<'a> {
    fn skip_space(&mut self) {
        loop {
            self.input = self.input.trim_start();
            if let Some(comment) = self.input.strip_prefix("//") {
                self.input = comment.split_once('\n').map_or("", |(_, rest)| rest);
            } else {
                return;
            }
        }
    }

    fn take(&mut self, token: char) -> bool {
        self.skip_space();
        if let Some(rest) = self.input.strip_prefix(token) {
            self.input = rest;
            true
        } else {
            false
        }
    }

    fn expect(&mut self, token: char) -> Result<(), String> {
        if self.take(token) {
            Ok(())
        } else {
            Err(format!("se esperaba `{token}` en live_view!"))
        }
    }

    fn word(&mut self) -> Result<&'a str, String> {
        self.skip_space();
        let length = self
            .input
            .bytes()
            .take_while(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
            .count();
        if length == 0 {
            return Err("se esperaba un widget o un número".into());
        }
        let (word, rest) = self.input.split_at(length);
        self.input = rest;
        Ok(word)
    }

    fn literal(&mut self) -> Result<String, String> {
        self.expect('"')?;
        let mut value = String::new();
        let mut escaped = false;
        for (index, ch) in self.input.char_indices() {
            match (escaped, ch) {
                (true, '"' | '\\') => {
                    value.push(ch);
                    escaped = false;
                }
                (true, _) => return Err("escape no admitido en live_view!".into()),
                (false, '\\') => escaped = true,
                (false, '"') => {
                    self.input = &self.input[index + 1..];
                    if value.trim().is_empty() || value.trim() != value {
                        return Err(
                            "se esperaba un literal de texto sin espacios exteriores".into()
                        );
                    }
                    return Ok(value);
                }
                (_, ch) if ch.is_control() => return Err("usa un literal de una sola línea".into()),
                (_, ch) => value.push(ch),
            }
        }
        Err("literal de texto sin cerrar".into())
    }

    fn widget(&mut self, depth: usize) -> Result<(), String> {
        if depth > 32 {
            return Err("live_view! admite hasta 32 niveles".into());
        }
        let name = self.word()?;
        self.expect('(')?;
        self.output.extend(std::iter::repeat_n(' ', depth * 2));
        self.output.push_str(name);
        match name {
            "center" => {
                self.output.push('\n');
                self.widget(depth + 1)?;
            }
            "row" | "column" => {
                let gap = self.word()?;
                writeln!(self.output, " {gap}").unwrap();
                self.expect(',')?;
                self.expect('[')?;
                while !self.take(']') {
                    self.widget(depth + 1)?;
                    if !self.take(',') {
                        self.expect(']')?;
                        break;
                    }
                }
            }
            "panel" => {
                let color = self.literal()?;
                self.expect(',')?;
                let padding = self.word()?;
                self.expect(',')?;
                let radius = self.word()?;
                self.expect(',')?;
                writeln!(self.output, " {color} {padding} {radius}").unwrap();
                self.widget(depth + 1)?;
            }
            "text" | "value" | "button" => {
                if name == "button" {
                    let id = self.word()?;
                    write!(self.output, " {id}").unwrap();
                    self.expect(',')?;
                }
                let color = self.literal()?;
                self.expect(',')?;
                let label = self.literal()?;
                writeln!(self.output, " {color} {label}").unwrap();
            }
            _ => return Err(format!("widget no admitido en live_view!: {name}")),
        }
        self.take(',');
        self.expect(')')
    }

    fn expect_word(&mut self, word: &str) -> Result<(), String> {
        if self.word()? == word {
            Ok(())
        } else {
            Err(format!("se esperaba `{word}` en la región Rust"))
        }
    }

    fn integer<T: std::str::FromStr>(&mut self) -> Result<T, String> {
        self.word()?
            .parse()
            .map_err(|_| "se esperaba un entero dentro del rango admitido".into())
    }

    fn rgb(&mut self) -> Result<String, String> {
        self.expect_word("Color")?;
        self.expect('(')?;
        let r = self.integer::<u8>()?;
        self.expect(',')?;
        let g = self.integer::<u8>()?;
        self.expect(',')?;
        let b = self.integer::<u8>()?;
        self.take(',');
        self.expect(')')?;
        Ok(format!("#{r:02X}{g:02X}{b:02X}"))
    }

    fn rust_label(&mut self) -> Result<(&'static str, String), String> {
        self.skip_space();
        if self.input.starts_with('"') {
            return Ok(("text", self.literal()?));
        }
        self.expect_word("self")?;
        self.expect('.')?;
        self.expect_word("live_value")?;
        self.expect('(')?;
        let key = self.literal()?;
        self.expect(')')?;
        self.expect('.')?;
        self.expect_word("unwrap_or_default")?;
        self.expect('(')?;
        self.expect(')')?;
        Ok(("value", key))
    }

    fn rust_widget(&mut self, depth: usize) -> Result<RustWidget, String> {
        if depth > 32 {
            return Err("la región Rust admite hasta 32 niveles".into());
        }
        let kind = self.word()?;
        let method = if kind == "theme" {
            self.expect('.')?;
            self.word()?
        } else {
            self.expect(':')?;
            self.expect(':')?;
            self.expect_word("new")?;
            "new"
        };
        self.expect('(')?;
        let default = || "-".to_owned();
        let mut widget = match (kind, method) {
            ("Center", "new") => RustWidget::Center(Box::new(self.rust_widget(depth + 1)?)),
            ("Column", "new") => RustWidget::Stack("column", 0, Vec::new()),
            ("Row", "new") => RustWidget::Stack("row", 0, Vec::new()),
            ("Container", "new") => RustWidget::Container(default(), 0, 0, None),
            ("Text", "new") | ("theme", "text") => {
                let (kind, text) = self.rust_label()?;
                RustWidget::Text(kind, default(), text)
            }
            ("theme", "filled_tonal_button") => {
                self.expect_word("ButtonId")?;
                self.expect('(')?;
                let id = self.integer()?;
                self.expect(')')?;
                self.expect(',')?;
                RustWidget::Button(id, default(), self.literal()?)
            }
            _ => {
                return Err(format!(
                    "widget Rust todavía no recargable: {kind}.{method}"
                ));
            }
        };
        self.take(',');
        self.expect(')')?;
        while self.take('.') {
            let method = self.word()?;
            self.expect('(')?;
            match (&mut widget, method) {
                (_, "build") => {}
                (RustWidget::Stack(_, spacing, _), "spacing" | "gap") => {
                    *spacing = self.integer()?
                }
                (RustWidget::Stack(_, _, children), "child") => {
                    children.push(self.rust_widget(depth + 1)?)
                }
                (RustWidget::Container(_, _, _, child), "child") => {
                    *child = Some(Box::new(self.rust_widget(depth + 1)?))
                }
                (
                    RustWidget::Container(color, _, _, _) | RustWidget::Button(_, color, _),
                    "background",
                ) => *color = self.rgb()?,
                (RustWidget::Container(_, padding, _, _), "padding") => {
                    *padding = self.integer()?
                }
                (RustWidget::Container(_, _, radius, _), "rounded") => *radius = self.integer()?,
                (RustWidget::Text(_, color, _), "color") => *color = self.rgb()?,
                _ => return Err(format!("modificador Rust todavía no recargable: {method}")),
            }
            self.take(',');
            self.expect(')')?;
        }
        Ok(widget)
    }

    fn at_child_start(&self) -> bool {
        let input = self.input.trim_start();
        let mut chars = input.chars();
        match chars.next() {
            Some(c) if c.is_ascii_uppercase() => {}
            _ => return false,
        }
        let word_len = input
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .map(|c| c.len_utf8())
            .sum::<usize>();
        matches!(
            input[word_len..].trim_start().chars().next(),
            Some('{') | Some('(')
        )
    }

    fn at_prop_start(&self) -> bool {
        let input = self.input.trim_start();
        let mut chars = input.chars();
        match chars.next() {
            Some(c) if c.is_ascii_lowercase() || c == '_' => {}
            _ => return false,
        }
        let word_len = input
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .map(|c| c.len_utf8())
            .sum::<usize>();
        let rest = &input[word_len..];
        let rest = rest.trim_start();
        rest.starts_with(':') && !rest.starts_with("::")
    }

    /// Consumes one prop value token stream (balanced
    /// groups and strings aware), stopping before the next
    /// prop, child component or closing brace at depth 0.
    fn skip_balanced_value(&mut self) {
        let mut depth: i32 = 0;
        loop {
            self.skip_space();
            if self.input.is_empty() {
                return;
            }
            if depth == 0
                && (self.input.starts_with('}') || self.at_prop_start() || self.at_child_start())
            {
                return;
            }
            let mut chars = self.input.chars();
            let ch = chars.next().unwrap_or_default();
            if ch == '"' {
                self.input = &self.input[1..];
                self.skip_string_body();
                continue;
            }
            match ch {
                '(' | '{' | '[' => depth += 1,
                ')' | '}' | ']' => depth -= 1,
                _ => {}
            }
            self.input = &self.input[ch.len_utf8()..];
        }
    }

    fn skip_string_body(&mut self) {
        let mut escaped = false;
        for (index, ch) in self.input.char_indices() {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                self.input = &self.input[index + 1..];
                return;
            }
        }
        self.input = "";
    }

    /// Captures parenthesized content (the opening `(` was
    /// consumed) up to and past its matching `)`.
    fn capture_paren_content(&mut self) -> Result<String, String> {
        let start = self.input;
        let mut depth: i32 = 1;
        let mut index = 0usize;
        let bytes = self.input.as_bytes();
        while index < bytes.len() {
            match bytes[index] {
                b'"' => {
                    index += 1;
                    let mut escaped = false;
                    while index < bytes.len() {
                        let b = bytes[index];
                        index += 1;
                        if escaped {
                            escaped = false;
                        } else if b == b'\\' {
                            escaped = true;
                        } else if b == b'"' {
                            break;
                        }
                    }
                }
                b'(' => {
                    depth += 1;
                    index += 1;
                }
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        let content = start[..index].to_owned();
                        self.input = &start[index + 1..];
                        return Ok(content);
                    }
                    index += 1;
                }
                _ => index += 1,
            }
        }
        Err("unterminated parenthesized value in declarative widget".into())
    }

    /// Parses one `ui!` widget node into the `RustWidget`
    /// subset (the same reloadable subset as the builder
    /// path). `source` resolves `const NAME: ButtonId`.
    fn rust_widget_ui(&mut self, depth: usize, source: &str) -> Result<RustWidget, String> {
        if depth > 32 {
            return Err("declarative region supports at most 32 levels".into());
        }
        let name = self.word()?;
        match name {
            "Center" => {
                self.expect('{')?;
                self.skip_space();
                let child = self.rust_widget_ui(depth + 1, source)?;
                self.skip_space();
                self.expect('}')?;
                Ok(RustWidget::Center(Box::new(child)))
            }
            "Column" | "Row" => {
                let axis = if name == "Column" { "column" } else { "row" };
                self.expect('{')?;
                let mut spacing = 0usize;
                let mut children = Vec::new();
                loop {
                    self.skip_space();
                    if self.take('}') {
                        break;
                    }
                    if self.at_prop_start() {
                        let prop = self.word()?;
                        self.expect(':')?;
                        match prop {
                            "spacing" | "gap" => spacing = self.integer()?,
                            "stretch" => {
                                self.skip_balanced_value();
                            }
                            other => {
                                return Err(format!(
                                    "declarative prop not yet reloadable: {name}.{other}"
                                ));
                            }
                        }
                        continue;
                    }
                    children.push(self.rust_widget_ui(depth + 1, source)?);
                }
                Ok(RustWidget::Stack(axis, spacing, children))
            }
            "Container" => {
                self.expect('{')?;
                let mut color = "-".to_owned();
                let mut padding = 0usize;
                let mut radius = 0usize;
                let mut child = None;
                loop {
                    self.skip_space();
                    if self.take('}') {
                        break;
                    }
                    if self.at_prop_start() {
                        let prop = self.word()?;
                        self.expect(':')?;
                        match prop {
                            "background" => {
                                if self.input.trim_start().starts_with("Color(") {
                                    color = self.rgb()?;
                                } else {
                                    self.skip_balanced_value();
                                }
                            }
                            "padding" => padding = self.integer()?,
                            "rounded" => radius = self.integer()?,
                            _ => self.skip_balanced_value(),
                        }
                        continue;
                    }
                    if child.is_some() {
                        return Err("Container supports one declarative child".into());
                    }
                    child = Some(Box::new(self.rust_widget_ui(depth + 1, source)?));
                }
                Ok(RustWidget::Container(color, padding, radius, child))
            }
            "Text" => {
                self.expect('(')?;
                let arg = self.capture_paren_content()?;
                let (kind, text) = {
                    let mut label_parser = Parser {
                        input: &arg,
                        output: String::new(),
                    };
                    label_parser.skip_space();
                    if label_parser.input.starts_with('"') {
                        ("text", label_parser.literal()?)
                    } else {
                        label_parser.rust_label().map_err(|_| {
                            "declarative Text supports a literal or live_value label".to_string()
                        })?
                    }
                };
                let mut color = "-".to_owned();
                if self.take('{') {
                    loop {
                        self.skip_space();
                        if self.take('}') {
                            break;
                        }
                        if !self.at_prop_start() {
                            return Err("expected a prop in declarative Text".into());
                        }
                        let prop = self.word()?;
                        self.expect(':')?;
                        if prop == "color" && self.input.trim_start().starts_with("Color(") {
                            color = self.rgb()?;
                        } else {
                            self.skip_balanced_value();
                        }
                    }
                }
                Ok(RustWidget::Text(kind, color, text))
            }
            "Button" => {
                self.expect('(')?;
                let label = self.literal()?;
                self.expect(')')?;
                let mut id: Option<u64> = None;
                if self.take('{') {
                    loop {
                        self.skip_space();
                        if self.take('}') {
                            break;
                        }
                        if !self.at_prop_start() {
                            return Err("expected a prop in declarative Button".into());
                        }
                        let prop = self.word()?;
                        self.expect(':')?;
                        match prop {
                            "id" | "on_click" => {
                                let rest = self.input.trim_start();
                                if let Some(inner) = rest.strip_prefix("ButtonId(") {
                                    let digits: String =
                                        inner.chars().take_while(|c| c.is_ascii_digit()).collect();
                                    id = digits.parse().ok();
                                    self.skip_balanced_value();
                                } else {
                                    let ident: String = rest
                                        .chars()
                                        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                                        .collect();
                                    id = const_button_id(source, &ident);
                                    self.skip_balanced_value();
                                }
                            }
                            _ => self.skip_balanced_value(),
                        }
                    }
                }
                let id = id.ok_or_else(|| {
                    "declarative Button without a resolvable ButtonId".to_string()
                })?;
                Ok(RustWidget::Button(id, "-".to_owned(), label))
            }
            other => Err(format!("declarative widget not yet reloadable: {other}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{inline_changes, rust_widget_changes, scaffold_changes};

    #[test]
    fn detects_scaffold_body_edits_without_an_annotation() {
        let local = r#"
            let body = Center::new(theme.text("Antes")).build();
            Scaffold::new(body).app_bar(theme.text("Título"))
        "#;
        let direct = r#"
            Scaffold::new(Center::new(theme.text("Antes")).build())
                .app_bar(theme.text("Título"))
        "#;
        for source in [local, direct] {
            let changed = source.replace("Antes", "Después");
            assert_eq!(
                scaffold_changes(source, &changed).unwrap().unwrap(),
                [(
                    crate::material::SCAFFOLD_BODY_REGION.into(),
                    "center\n  text - Después\n".into()
                )],
            );
            assert!(
                scaffold_changes(source, &changed.replace("Título", "Otro"))
                    .unwrap()
                    .is_none()
            );
        }
    }

    #[test]
    fn declarative_scaffold_body_edits_translate_like_builders() {
        let source = r#"
            const INCREMENT: ButtonId = ButtonId(1);
            fn build() -> View {
                ui!(ctx;
                    Scaffold {
                        title: "Título"
                        Center {
                            Column {
                                spacing: 16
                                Text(self.live_value("count").unwrap_or_default()) {}
                                Button("Increment") { on_click: INCREMENT }
                            }
                        }
                    }
                )
            }
        "#;
        let changed = source.replace("\"Increment\"", "\"Add one\"");
        assert_eq!(
            scaffold_changes(source, &changed).unwrap().unwrap(),
            [(
                crate::material::SCAFFOLD_BODY_REGION.into(),
                "center\n  column 16\n    value - count\n    button 1 - Add one\n".into()
            )],
        );
        assert!(
            scaffold_changes(source, &changed.replace("Título", "Otro"))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn standard_rust_widgets_translate_without_executing_application_code() {
        let before = r#"let body = live_region("counter", Center::new(Column::new()
            .spacing(16)
            .child(theme.text(self.live_value("count").unwrap_or_default()))
            .build()).build());"#;
        let after = r#"let body = live_region("counter", Center::new(Container::new()
            .padding(24).rounded(20).background(Color(245, 232, 255))
            .child(Row::new().spacing(12)
                .child(Text::new("Vista en vivo").color(Color(71, 37, 99)))
                .child(theme.text(self.live_value("count").unwrap_or_default()))
                .child(theme.filled_tonal_button(ButtonId(1), "Sumar"))
                .build())
            .build()).build());"#;
        assert_eq!(
            rust_widget_changes(before, after).unwrap().unwrap(),
            [(
                "counter".into(),
                concat!(
                    "center\n  panel #F5E8FF 24 20\n    row 12\n",
                    "      text #472563 Vista en vivo\n",
                    "      value - count\n",
                    "      button 1 - Sumar\n",
                )
                .into()
            )]
        );
        assert!(
            rust_widget_changes(before, &format!("{after}\nself.logic();"))
                .unwrap()
                .is_none()
        );
        assert!(
            rust_widget_changes(before, &after.replace("rounded(20)", "rounded(radius)")).is_err()
        );
    }

    #[test]
    fn updates_nested_widgets_and_colors_from_rust_source() {
        let before = r#"let body = live_view!(counter = center(column(16, [value("-", "count")]))).build(theme, bindings);"#;
        let after = r##"let body = live_view!(counter = center(panel("#E5EEFF", 24, 20, row(12, [
            value("#263566", "count"),
            button(1, "#C3D6FF", "Sumar"),
        ])))).build(theme, bindings);"##;
        let updates = inline_changes(before, after).unwrap().unwrap();
        assert_eq!(
            updates,
            [("counter".into(), "center\n  panel #E5EEFF 24 20\n    row 12\n      value #263566 count\n      button 1 #C3D6FF Sumar\n".into())]
        );
        assert!(
            inline_changes(
                before,
                &after.replace("theme, bindings", "other_theme, bindings")
            )
            .unwrap()
            .is_none()
        );
        assert!(inline_changes(before, &after.replace("#E5EEFF", "#incorrecto")).is_err());
    }
}
