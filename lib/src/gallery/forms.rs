//! M07.3 gallery screen: professional forms and advanced
//! inputs (single-line and multiline text fields, validation,
//! search, select, segmented control, scoped theme override
//! and one integrated submission form). Button ids
//! 1500..=1531 belong to this screen; see the constants below.

use super::{section, wrapped_text};
use crate::material::MaterialTheme;
use crate::widgets::{
    BuildContext, Button, Column, IconGlyph, SearchField, SegmentedControl, Select, SelectOption,
    SelectState, TextField, TextFieldState, ValidationTiming, WidgetKey, min_length_validator,
    required_validator,
};
use crate::{ButtonId, ScrollId, View};

const SINGLE_BUTTON: ButtonId = ButtonId(1500);
const MULTILINE_BUTTON: ButtonId = ButtonId(1501);
const VALIDATION_NAME_BUTTON: ButtonId = ButtonId(1502);
const VALIDATION_EMAIL_BUTTON: ButtonId = ButtonId(1503);
const SEARCH_BUTTON: ButtonId = ButtonId(1504);
const SEARCH_CLEAR_BUTTON: ButtonId = ButtonId(1505);
const SELECT_BUTTON: ButtonId = ButtonId(1506);
// Select options occupy 1507..=1513 (seven options).
const SELECT_FIRST_OPTION: ButtonId = ButtonId(1507);
const SELECT_BARRIER: ButtonId = ButtonId(1514);
const SELECT_SCROLL: ScrollId = ScrollId(1515);
// Segmented options occupy 1516..=1519.
const SEGMENTED_FIRST: ButtonId = ButtonId(1516);
const FORM_NAME_BUTTON: ButtonId = ButtonId(1520);
const FORM_EMAIL_BUTTON: ButtonId = ButtonId(1521);
const FORM_PLAN_BUTTON: ButtonId = ButtonId(1522);
// Plan options occupy 1523..=1525.
const FORM_PLAN_FIRST_OPTION: ButtonId = ButtonId(1523);
const FORM_PLAN_BARRIER: ButtonId = ButtonId(1526);
const FORM_PLAN_SCROLL: ScrollId = ScrollId(1527);
const FORM_SUBMIT_BUTTON: ButtonId = ButtonId(1528);
const DISABLED_BUTTON: ButtonId = ButtonId(1529);
const READONLY_BUTTON: ButtonId = ButtonId(1530);
const SCOPED_BUTTON: ButtonId = ButtonId(1531);
const BIDI_BUTTON: ButtonId = ButtonId(1532);

fn key(name: &str) -> WidgetKey {
    WidgetKey::new("gallery-forms", name)
}

/// Integrated-form demo state: only the submit attempt is
/// owned here; field values stay in their own widget states
/// and errors are computed at build from them.
#[derive(Debug, Clone, Default)]
struct FormDemoState {
    submitted: bool,
}

pub(super) fn build(
    app: &super::GalleryApp,
    theme: &MaterialTheme,
    ctx: &mut BuildContext,
) -> View {
    let opposite = if app.dark {
        MaterialTheme::light()
    } else {
        MaterialTheme::dark()
    };

    // Current values are read with `peek_state` (no claim
    // of their own): the widgets below claim their states
    // when they build, and a second claim in the same pass
    // would be a duplicate-key error. On the first build
    // the peeks miss and the widget initials apply.
    let search_text = ctx
        .peek_state::<TextFieldState>(&key("search"))
        .map(|state| state.controller().text().to_string())
        .unwrap_or_else(|| "kairux".to_string());
    let (form_submitted, name_text, email_text, plan_selected) = {
        let submitted = ctx
            .state::<FormDemoState>(&key("form"), FormDemoState::default)
            .submitted;
        let peek_text = |name: &str| {
            ctx.peek_state::<TextFieldState>(&key(name))
                .map(|state| state.controller().text().to_string())
                .unwrap_or_default()
        };
        let plan = ctx
            .peek_state::<SelectState<String>>(&key("form-plan"))
            .and_then(|state| state.selected().cloned());
        (
            submitted,
            peek_text("form-name"),
            peek_text("form-email"),
            plan,
        )
    };
    let name_error =
        (form_submitted && name_text.trim().is_empty()).then(|| "Name is required".to_string());
    let email_error = (form_submitted && !email_text.contains('@'))
        .then(|| "Enter a valid email address".to_string());
    let plan_error =
        (form_submitted && plan_selected.is_none()).then(|| "Choose a plan".to_string());
    let form_valid = name_error.is_none() && email_error.is_none() && plan_error.is_none();
    ctx.bind_button(
        FORM_SUBMIT_BUTTON,
        key("form"),
        |state: &mut FormDemoState| {
            let changed = !state.submitted;
            state.submitted = true;
            changed
        },
    );
    let form_status = if !form_submitted {
        "Fill the form and submit."
    } else if form_valid {
        "Form submitted successfully."
    } else {
        "Fix the highlighted fields."
    };

    Column::new()
        .spacing(12)
        .stretch()
        .child(section(
            theme,
            "Text fields",
            "Single-line with label, required marker, supporting text and icons; multiline wraps and scrolls internally.",
            Column::new()
                .spacing(10)
                .stretch()
                .child(
                    TextField::new(key("single"), SINGLE_BUTTON)
                        .placeholder("Your name")
                        .label_text("Name")
                        .required(true)
                        .supporting_text("As it should appear on documents.")
                        .leading_icon(IconGlyph::Edit)
                        .trailing_icon(IconGlyph::Info)
                        .themed()
                        .build(ctx),
                )
                .child(
                    TextField::new(key("multiline"), MULTILINE_BUTTON)
                        .initial(
                            "First line of the note.\nSecond line wraps at the width of the field when the text is long enough to need it.",
                        )
                        .placeholder("Write a note")
                        .label_text("Notes")
                        .supporting_text("Enter inserts a line break; max five visible lines.")
                        .min_lines(2)
                        .max_lines(5)
                        .themed()
                        .build(ctx),
                )
                .child(
                    TextField::new(key("bidi"), BIDI_BUTTON)
                        .initial("English 123 · العربية · עברית")
                        .label_text("Bidirectional editing")
                        .supporting_text("Use arrow keys and select text across writing directions.")
                        .min_lines(2)
                        .max_lines(4)
                        .themed()
                        .build(ctx),
                )
                .child(
                    TextField::new(key("disabled"), DISABLED_BUTTON)
                        .initial("Unavailable")
                        .label_text("Disabled")
                        .enabled(false)
                        .themed()
                        .build(ctx),
                )
                .child(
                    TextField::new(key("readonly"), READONLY_BUTTON)
                        .initial("Read-only value")
                        .label_text("Read-only")
                        .readonly(true)
                        .themed()
                        .build(ctx),
                ),
        ))
        .child(section(
            theme,
            "Validation",
            "OnBlur shows after leaving the field; Immediate validates live. Fixing the value clears the error.",
            Column::new()
                .spacing(10)
                .stretch()
                .child(
                    TextField::new(key("validation-name"), VALIDATION_NAME_BUTTON)
                        .placeholder("At least 3 characters")
                        .label_text("Username")
                        .required(true)
                        .validator(min_length_validator(3, "Use at least 3 characters"))
                        .validation_timing(ValidationTiming::OnBlur)
                        .supporting_text("Validated when the field loses focus.")
                        .themed()
                        .build(ctx),
                )
                .child(
                    TextField::new(key("validation-email"), VALIDATION_EMAIL_BUTTON)
                        .placeholder("you@example.com")
                        .label_text("Email")
                        .validator(|text: &str| {
                            if text.contains('@') {
                                None
                            } else {
                                Some("Enter a valid email address".to_string())
                            }
                        })
                        .validation_timing(ValidationTiming::Immediate)
                        .themed()
                        .build(ctx),
                ),
        ))
        .child(section(
            theme,
            "Search",
            "SearchField composes TextField with search and clear actions; filtering stays application-owned.",
            SearchField::new(key("search"), SEARCH_BUTTON, SEARCH_CLEAR_BUTTON)
                .initial("kairux")
                .placeholder("Type to search")
                .label_text("Search")
                .supporting_text(format!("Current search: \"{search_text}\""))
                .themed_with(theme)
                .build(ctx),
        ))
        .child(section(
            theme,
            "Select",
            "Popup options through the overlay host; barrier, Back and Escape dismiss; options beyond six scroll.",
            Select::new(
                key("theme-select"),
                SELECT_BUTTON,
                SELECT_FIRST_OPTION,
                SELECT_BARRIER,
                SELECT_SCROLL,
            )
            .label_text("Theme preference")
            .placeholder("Choose a theme")
            .supporting_text("Open the list and pick an option.")
            .options(vec![
                SelectOption::new("light", "Light"),
                SelectOption::new("dark", "Dark"),
                SelectOption::new("system", "System"),
                SelectOption::new("contrast", "High contrast"),
                SelectOption::new("sepia", "Sepia").enabled(false),
                SelectOption::new("mono", "Monochrome"),
                SelectOption::new("solarized", "Solarized"),
            ])
            .themed_with(theme)
            .build(ctx),
        ))
        .child(section(
            theme,
            "Segmented control",
            "Single selection over Button semantics; arrows move the selection when a segment is focused.",
            SegmentedControl::new(key("period"), SEGMENTED_FIRST)
                .label_text("Period")
                .option("day", "Day")
                .option("week", "Week")
                .option("month", "Month")
                .option("year", "Year")
                .initial("week")
                .themed_with(theme)
                .build(ctx),
        ))
        .child(section(
            theme,
            "Scoped theme override",
            "This field always resolves against the opposite theme, regardless of the application theme.",
            TextField::new(key("scoped"), SCOPED_BUTTON)
                .placeholder("Scoped field")
                .label_text("Always opposite theme")
                .themed_with(&opposite)
                .build(ctx),
        ))
        .child(section(
            theme,
            "Integrated form",
            "Submit validates every field; errors are controlled from form state computed at build.",
            Column::new()
                .spacing(10)
                .stretch()
                .child(
                    TextField::new(key("form-name"), FORM_NAME_BUTTON)
                        .placeholder("Your name")
                        .label_text("Name")
                        .required(true)
                        .validator(required_validator("Name is required"))
                        .validation_timing(ValidationTiming::OnSubmit)
                        .error(name_error.clone())
                        .themed()
                        .build(ctx),
                )
                .child(
                    TextField::new(key("form-email"), FORM_EMAIL_BUTTON)
                        .placeholder("you@example.com")
                        .label_text("Email")
                        .validator(|text: &str| {
                            if text.contains('@') {
                                None
                            } else {
                                Some("Enter a valid email address".to_string())
                            }
                        })
                        .validation_timing(ValidationTiming::OnSubmit)
                        .error(email_error.clone())
                        .themed()
                        .build(ctx),
                )
                .child(
                    Select::new(
                        key("form-plan"),
                        FORM_PLAN_BUTTON,
                        FORM_PLAN_FIRST_OPTION,
                        FORM_PLAN_BARRIER,
                        FORM_PLAN_SCROLL,
                    )
                    .label_text("Plan")
                    .required(true)
                    .placeholder("Choose a plan")
                    .error(plan_error.clone())
                    .option("free".to_string(), "Free")
                    .option("pro".to_string(), "Pro")
                    .option("team".to_string(), "Team")
                    .themed_with(theme)
                    .build(ctx),
                )
                .child(
                    Button::new("Submit form")
                        .id(FORM_SUBMIT_BUTTON)
                        .variant_with_theme(theme, crate::widgets::ComponentVariant::Primary)
                        .build_with_context(ctx),
                )
                .child(wrapped_text(theme, form_status)),
        ))
        .build()
}
