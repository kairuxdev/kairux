//! Devanagari syllable shaping (Hindi, Marathi, Nepali,
//! Sanskrit).
//!
//! Follows the OpenType Indic model: split the run into
//! syllables, reorder each one around its base consonant,
//! apply the basic features in order, reorder again the signs
//! that depend on the glyphs just formed (short i, reph), and
//! apply the presentation features.
//! <https://learn.microsoft.com/typography/script-development/devanagari>
//!
//! Where the specification is ambiguous the behaviour matches
//! HarfBuzz, which is also the reference used to test it.

use super::gsub::{ClassCache, ExecState, GlyphItem, GsubProgram, Joiners, exec_scan};
use super::opentype::GdefTable;
use super::{FontId, GlyphId};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Category {
    #[default]
    Other,
    Consonant,
    /// Consonant that can become a reph.
    Ra,
    Vowel,
    Nukta,
    Halant,
    Zwnj,
    Zwj,
    Matra,
    /// Anusvara, visarga and similar syllable modifiers.
    Modifier,
    /// Vedic accents.
    Accent,
    /// Digits and other bases without a letter.
    Placeholder,
    DottedCircle,
    Symbol,
}

/// Sorting key inside a syllable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
enum Position {
    #[default]
    Start,
    Reph,
    PreMatra,
    PreConsonant,
    Base,
    BelowConsonant,
    AfterSub,
    PostConsonant,
    Modifier,
    End,
}

/// Basic features limited to part of a syllable, as bits.
pub(super) const RPHF: u8 = 1;
pub(super) const HALF: u8 = 2;
pub(super) const BLWF: u8 = 4;
pub(super) const ABVF: u8 = 8;
pub(super) const PSTF: u8 = 16;

/// Features applied one after another between both
/// reorderings. Zero means the whole syllable.
pub(super) const BASIC_FEATURES: [(&[u8; 4], u8); 10] = [
    (b"nukt", 0),
    (b"akhn", 0),
    (b"rphf", RPHF),
    (b"rkrf", 0),
    (b"blwf", BLWF),
    (b"abvf", ABVF),
    (b"half", HALF),
    (b"pstf", PSTF),
    (b"vatu", 0),
    (b"cjct", 0),
];
/// Applied to one syllable at a time after reordering.
pub(super) const LATE_FEATURES: [&[u8; 4]; 5] = [b"pres", b"abvs", b"blws", b"psts", b"haln"];
/// Applied together with the late ones, across syllables.
pub(super) const RUN_FEATURES: [&[u8; 4]; 6] =
    [b"abvm", b"blwm", b"calt", b"clig", b"rclt", b"rlig"];

/// Lookups of a Devanagari program by stage, as indexes into
/// `GsubProgram::plans`.
#[derive(Debug, Clone, Default)]
pub(crate) struct Stages {
    /// The font only has the older `deva` rules, which expect
    /// the halant after a below-base consonant.
    pub old_spec: bool,
    /// `locl` and `ccmp`.
    pub early: Vec<usize>,
    /// One list per entry of `BASIC_FEATURES`.
    pub basic: [Vec<usize>; BASIC_FEATURES.len()],
    /// Late lookups in font order; true when limited to one
    /// syllable.
    pub late: Vec<(usize, bool)>,
}

impl Stages {
    fn basic(&self, tag: &[u8; 4]) -> &[usize] {
        BASIC_FEATURES
            .iter()
            .position(|(feature, _)| *feature == tag)
            .map_or(&[], |index| &self.basic[index])
    }
}

/// Per-glyph state while a run is shaped.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct GlyphState {
    category: Category,
    position: Position,
    /// Limited basic features enabled for this glyph.
    pub(super) mask: u8,
    /// Neighbouring syllables always have different numbers.
    syllable: u16,
    ligated: bool,
    multiplied: bool,
}

impl GlyphState {
    /// State of a glyph formed by joining `count` glyphs, the
    /// first of which is `self`.
    pub(super) fn after_ligature(self, count: usize) -> Self {
        Self {
            ligated: self.ligated || count > 1,
            multiplied: self.multiplied && count == 1,
            ..self
        }
    }

    /// State of each glyph that replaces `self`.
    pub(super) fn after_multiple(self, count: usize) -> Self {
        Self {
            multiplied: self.multiplied || count > 1,
            ..self
        }
    }

    /// The category describes the source character, so it no
    /// longer applies once the glyph is a ligature.
    fn is(self, category: Category) -> bool {
        !self.ligated && self.category == category
    }

    fn is_joiner(self) -> bool {
        self.is(Category::Zwj) || self.is(Category::Zwnj)
    }

    /// Letters and stand-alone bases behave alike.
    fn is_consonant(self) -> bool {
        use Category::*;
        !self.ligated
            && matches!(
                self.category,
                Consonant | Ra | Vowel | Placeholder | DottedCircle
            )
    }

    fn is_reph(self) -> bool {
        self.ligated && !self.multiplied
    }
}

fn classify(character: char) -> (Category, Position) {
    use Category as C;
    use Position as P;
    match character {
        '\u{0930}' => (C::Ra, P::Base),
        '\u{0915}'..='\u{0939}' | '\u{0958}'..='\u{095F}' | '\u{0978}'..='\u{097F}' => {
            (C::Consonant, P::Base)
        }
        '\u{0904}'..='\u{0914}'
        | '\u{0960}'
        | '\u{0961}'
        | '\u{0972}'..='\u{0977}'
        | '\u{A8FE}' => (C::Vowel, P::Base),
        '\u{093C}' => (C::Nukta, P::End),
        '\u{094D}' => (C::Halant, P::End),
        '\u{200C}' => (C::Zwnj, P::End),
        '\u{200D}' => (C::Zwj, P::End),
        '\u{093F}' | '\u{094E}' => (C::Matra, P::PreMatra),
        '\u{093A}'
        | '\u{093B}'
        | '\u{093E}'
        | '\u{0940}'..='\u{094C}'
        | '\u{094F}'
        | '\u{0955}'..='\u{0957}'
        | '\u{0962}'
        | '\u{0963}'
        | '\u{A8FF}' => (C::Matra, P::AfterSub),
        '\u{0900}'..='\u{0903}' | '\u{0953}' | '\u{0954}' => (C::Modifier, P::Modifier),
        '\u{0951}' | '\u{0952}' | '\u{1CD0}'..='\u{1CE8}' | '\u{A8E0}'..='\u{A8F1}' => {
            (C::Accent, P::Modifier)
        }
        '\u{093D}' => (C::Symbol, P::Modifier),
        '\u{0966}'..='\u{096F}'
        | '\u{00A0}'
        | '\u{00D7}'
        | '\u{2012}'..='\u{2015}'
        | '\u{2022}'
        | '\u{25FB}'..='\u{25FE}' => (C::Placeholder, P::Base),
        '\u{25CC}' => (C::DottedCircle, P::Base),
        _ => (C::Other, P::End),
    }
}

/// Reads one syllable from the start of a category slice.
struct Scanner<'a> {
    glyphs: &'a [GlyphItem],
    at: usize,
}

impl Scanner<'_> {
    fn peek(&self, ahead: usize) -> Category {
        self.glyphs
            .get(self.at + ahead)
            .map_or(Category::Other, |glyph| glyph.indic.category)
    }

    fn eat(&mut self, category: Category) -> bool {
        let found = self.peek(0) == category;
        self.at += usize::from(found);
        found
    }

    fn eat_joiner(&mut self) -> bool {
        self.eat(Category::Zwj) || self.eat(Category::Zwnj)
    }

    fn nuktas(&mut self) {
        let _ = self.eat(Category::Nukta) && self.eat(Category::Nukta);
    }

    /// Optional joiner, halant and trailing ZWJ.
    fn halant(&mut self) -> bool {
        let start = self.at;
        self.eat_joiner();
        if !self.eat(Category::Halant) {
            self.at = start;
            return false;
        }
        if self.eat(Category::Zwj) {
            self.eat(Category::Nukta);
        }
        true
    }

    fn consonant(&mut self) -> bool {
        if !(self.eat(Category::Consonant) || self.eat(Category::Ra)) {
            return false;
        }
        self.eat(Category::Zwj);
        self.nuktas();
        true
    }

    /// Everything after the first letter of a syllable.
    fn tail(&mut self) {
        let mut halant_ended = false;
        loop {
            let start = self.at;
            if !self.halant() {
                break;
            }
            if self.consonant() {
                continue;
            }
            // Either `H ZWNJ` or a plain halant group ends it.
            halant_ended = true;
            self.at = start;
            if self.peek(0) == Category::Halant && self.peek(1) == Category::Zwnj {
                self.at += 2;
            } else {
                self.halant();
            }
            break;
        }
        loop {
            let start = self.at;
            while self.eat_joiner() {}
            if halant_ended || !self.eat(Category::Matra) {
                self.at = start;
                break;
            }
            self.eat(Category::Nukta);
            self.eat(Category::Halant);
        }
        self.signs();
    }

    fn signs(&mut self) {
        let start = self.at;
        self.eat_joiner();
        if self.eat(Category::Modifier) {
            self.eat(Category::Modifier);
            self.eat(Category::Zwnj);
        } else {
            self.at = start;
        }
        while self.eat(Category::Accent) {}
    }

    /// Advances past one syllable. False when it must not be
    /// reordered.
    fn syllable(&mut self) -> bool {
        use Category::*;
        let start = self.at;
        let reph = self.peek(0) == Ra && self.peek(1) == Halant;
        let after_reph = if reph { self.peek(2) } else { self.peek(0) };
        match after_reph {
            Vowel => {
                self.at += if reph { 3 } else { 1 };
                self.nuktas();
                let tail = self.at;
                self.tail();
                if self.at == tail {
                    self.eat(Zwj);
                }
                true
            }
            DottedCircle => {
                self.at += if reph { 3 } else { 1 };
                self.nuktas();
                self.tail();
                true
            }
            _ if self.consonant() => {
                self.tail();
                if reph {
                    // Signs after a lone reph belong to it.
                    let mut signs = Scanner {
                        glyphs: self.glyphs,
                        at: start + 2,
                    };
                    signs.nuktas();
                    signs.tail();
                    self.at = self.at.max(signs.at);
                }
                true
            }
            Placeholder => {
                self.at += 1;
                self.nuktas();
                self.tail();
                true
            }
            Symbol => {
                self.at += 1;
                self.eat(Nukta);
                self.signs();
                false
            }
            _ => {
                // Signs without a letter to carry them.
                self.nuktas();
                self.tail();
                if self.at > start {
                    return true;
                }
                self.at += 1;
                false
            }
        }
    }
}

/// End of the syllable that starts at `start`.
fn syllable_end(glyphs: &[GlyphItem], start: usize, hi: usize) -> usize {
    let syllable = glyphs[start].indic.syllable;
    (start + 1..hi)
        .find(|&index| glyphs[index].indic.syllable != syllable)
        .unwrap_or(hi)
}

/// Shapes `glyphs[lo..hi]`, one Devanagari run.
#[allow(clippy::too_many_arguments)] // same contract as `apply_program`
pub(super) fn shape(
    glyphs: &mut Vec<GlyphItem>,
    lo: usize,
    hi: usize,
    program: &GsubProgram,
    virama: Option<GlyphId>,
    state: &mut ExecState,
    adv: &mut dyn FnMut(FontId, GlyphId) -> f32,
    gdef: Option<&GdefTable<'_>>,
) {
    for index in lo..hi {
        let character = match glyphs[index].character {
            // Ra with nukta is a letter of its own.
            '\u{0930}' if index + 1 < hi && glyphs[index + 1].character == '\u{093C}' => '\u{0931}',
            character => character,
        };
        let (category, position) = classify(character);
        glyphs[index].indic = GlyphState {
            category,
            position,
            ..GlyphState::default()
        };
    }
    // Syllable ends and whether they are reordered. Early
    // lookups may change the length, hence the numbers.
    let mut reordered = Vec::new();
    let mut start = lo;
    while start < hi {
        let mut scanner = Scanner {
            glyphs: &glyphs[..hi],
            at: start,
        };
        reordered.push(scanner.syllable());
        let end = scanner.at;
        for glyph in &mut glyphs[start..end] {
            glyph.indic.syllable = reordered.len() as u16;
        }
        start = end;
    }

    let stages = program.devanagari();
    let mut run = Run {
        hi,
        lo,
        program,
        classes: ClassCache::new(),
    };
    state.joiners = Joiners::Automatic;
    for &lookup in &stages.early {
        run.apply(glyphs, lookup, 0, true, state, adv, gdef);
    }
    let mut start = lo;
    for &reorder in &reordered {
        if start >= run.hi {
            break;
        }
        let end = syllable_end(glyphs, start, run.hi);
        if reorder {
            reorder_initial(&mut glyphs[start..end], program, stages, virama);
        }
        start = end;
    }
    state.joiners = Joiners::Manual;
    for (lookups, (_, mask)) in stages.basic.iter().zip(BASIC_FEATURES) {
        for &lookup in lookups {
            run.apply(glyphs, lookup, mask, true, state, adv, gdef);
        }
    }
    let mut start = lo;
    for &reorder in &reordered {
        if start >= run.hi {
            break;
        }
        let end = syllable_end(glyphs, start, run.hi);
        if reorder {
            reorder_final(&mut glyphs[start..end], virama);
        }
        start = end;
    }
    for &(lookup, per_syllable) in &stages.late {
        state.joiners = if per_syllable {
            Joiners::Manual
        } else {
            Joiners::Automatic
        };
        run.apply(glyphs, lookup, 0, per_syllable, state, adv, gdef);
    }
}

struct Run<'a> {
    lo: usize,
    hi: usize,
    program: &'a GsubProgram,
    classes: ClassCache,
}

impl Run<'_> {
    #[allow(clippy::too_many_arguments)] // same contract as `apply_program`
    fn apply(
        &mut self,
        glyphs: &mut Vec<GlyphItem>,
        lookup: usize,
        mask: u8,
        per_syllable: bool,
        state: &mut ExecState,
        adv: &mut dyn FnMut(FontId, GlyphId) -> f32,
        gdef: Option<&GdefTable<'_>>,
    ) {
        let plan = &self.program.plans[lookup];
        state.mask = mask;
        let mut start = self.lo;
        while start < self.hi {
            let old_end = if per_syllable {
                syllable_end(glyphs, start, self.hi)
            } else {
                self.hi
            };
            let mut end = old_end;
            exec_scan(
                glyphs,
                start,
                &mut end,
                plan,
                self.program,
                state,
                adv,
                gdef,
                &mut self.classes,
            );
            self.hi = self.hi + end - old_end;
            start = end;
        }
        state.mask = 0;
    }
}

/// Moves the glyphs of a syllable to the order in which the
/// font rules expect them and marks where they apply.
fn reorder_initial(
    glyphs: &mut [GlyphItem],
    program: &GsubProgram,
    stages: &Stages,
    virama: Option<GlyphId>,
) {
    use Category as C;
    use Position as P;
    let end = glyphs.len();
    // The new rules only count when they need no context.
    let forms = |tag: &[u8; 4], pair: [u16; 2]| {
        stages
            .basic(tag)
            .iter()
            .any(|&lookup| program.plans[lookup].would_substitute(pair, !stages.old_spec))
    };
    if let Some(GlyphId(virama)) = virama {
        for glyph in glyphs.iter_mut() {
            // Still a plain ra glyph, but its nukta follows.
            let rra = glyph.character == '\u{0930}' && glyph.indic.category != C::Ra;
            if glyph.indic.is_consonant() && glyph.indic.position == P::Base && !rra {
                // Fonts exist with either order in either script.
                let either =
                    |tag| forms(tag, [virama, glyph.id.0]) || forms(tag, [glyph.id.0, virama]);
                if either(b"blwf") || either(b"vatu") {
                    glyph.indic.position = P::BelowConsonant;
                } else if either(b"pstf") {
                    glyph.indic.position = P::PostConsonant;
                }
            }
        }
    }

    // Base: the last consonant without a below or post form,
    // leaving out an initial ra that becomes a reph.
    let mut base = end;
    let mut limit = 0;
    let mut has_reph = end >= 3
        && glyphs[0].indic.is(C::Ra)
        && glyphs[1].indic.is(C::Halant)
        && !glyphs[2].indic.is_joiner()
        && forms(b"rphf", [glyphs[0].id.0, glyphs[1].id.0]);
    if has_reph {
        limit = 2;
        base = 0;
    }
    let mut seen_below = false;
    for index in (limit..end).rev() {
        let glyph = glyphs[index].indic;
        if glyph.is_consonant() {
            base = index;
            match glyph.position {
                P::BelowConsonant => seen_below = true,
                P::PostConsonant if !seen_below => {}
                _ => break,
            }
        } else if index > 0 && glyph.is(C::Zwj) && glyphs[index - 1].indic.is(C::Halant) {
            // An explicit half form ends the search.
            break;
        }
    }
    if has_reph && base == 0 {
        has_reph = false;
    }

    for glyph in &mut glyphs[..base] {
        glyph.indic.position = glyph.indic.position.min(P::PreConsonant);
    }
    if base < end {
        glyphs[base].indic.position = P::Base;
    }
    if has_reph {
        glyphs[0].indic.position = P::Reph;
    }

    // Old rules expect the halant after the last consonant.
    if stages.old_spec
        && let Some(halant) = (base + 1..end).find(|&i| glyphs[i].indic.is(C::Halant))
        && let Some(last) = (halant + 1..end)
            .rev()
            .find(|&i| glyphs[i].indic.is_consonant())
    {
        glyphs[halant..=last].rotate_left(1);
    }

    // Nuktas, halants and joiners move with the glyph before.
    let mut previous = P::Start;
    for index in 0..end {
        let glyph = glyphs[index].indic;
        if matches!(glyph.category, C::Zwj | C::Zwnj | C::Nukta | C::Halant) {
            glyphs[index].indic.position = previous;
            // ... but a halant does not follow a short i.
            if glyph.category == C::Halant
                && previous == P::PreMatra
                && let Some(other) = glyphs[..index]
                    .iter()
                    .rev()
                    .map(|glyph| glyph.indic.position)
                    .find(|&position| position != P::PreMatra)
            {
                glyphs[index].indic.position = other;
            }
        } else if glyph.position != P::Modifier {
            previous = glyph.position;
        }
    }
    // Consonants after the base own what precedes them.
    let mut last = base;
    for index in base + 1..end {
        let glyph = glyphs[index].indic;
        if glyph.is_consonant() {
            for other in &mut glyphs[last + 1..index] {
                if other.indic.position < P::Modifier {
                    other.indic.position = glyph.position;
                }
            }
            last = index;
        } else if glyph.is(C::Matra) {
            last = index;
        }
    }

    glyphs.sort_by_key(|glyph| glyph.indic.position);

    let base = glyphs
        .iter()
        .position(|glyph| glyph.indic.position == P::Base)
        .unwrap_or(end);
    // Several short i signs: the last one goes first, each
    // still followed by its own nukta.
    let is_left = |glyph: &GlyphItem| glyph.indic.position == P::PreMatra;
    if let Some(first) = glyphs[..base].iter().position(is_left)
        && let Some(last) = glyphs[..base].iter().rposition(is_left)
        && first < last
    {
        glyphs[first..=last].reverse();
        let mut start = first;
        for index in first..=last {
            if glyphs[index].indic.is(C::Matra) {
                glyphs[start..=index].reverse();
                start = index + 1;
            }
        }
    }

    let before = if stages.old_spec { HALF } else { HALF | BLWF };
    for (index, glyph) in glyphs.iter_mut().enumerate() {
        if glyph.indic.position == P::Reph {
            glyph.indic.mask |= RPHF;
        }
        if index < base {
            glyph.indic.mask |= before;
        } else if index > base {
            glyph.indic.mask |= BLWF | ABVF | PSTF;
        }
    }
    if stages.old_spec {
        // A ra below a half form, unless ZWJ asks for the
        // eyelash form instead.
        for index in 0..base.saturating_sub(1) {
            if glyphs[index].indic.is(C::Ra)
                && glyphs[index + 1].indic.is(C::Halant)
                && (index + 2 == base || !glyphs[index + 2].indic.is(C::Zwj))
            {
                glyphs[index].indic.mask |= BLWF;
                glyphs[index + 1].indic.mask |= BLWF;
            }
        }
    }
    // ZWNJ asks for a visible halant instead of a half form.
    let mut explicit = false;
    for glyph in glyphs.iter_mut().rev() {
        if explicit {
            glyph.indic.mask &= !HALF;
            explicit = !glyph.indic.is_consonant();
        }
        explicit |= glyph.indic.is(C::Zwnj);
    }
}

/// Places the short i and the reph once the conjuncts that the
/// font can form are known.
fn reorder_final(glyphs: &mut [GlyphItem], virama: Option<GlyphId>) {
    use Category as C;
    use Position as P;
    let end = glyphs.len();
    for glyph in glyphs.iter_mut() {
        // A halant can be ligated and split again.
        if Some(glyph.id) == virama && glyph.indic.ligated && glyph.indic.multiplied {
            glyph.indic.category = C::Halant;
            glyph.indic.ligated = false;
            glyph.indic.multiplied = false;
        }
    }

    let mut base = glyphs
        .iter()
        .position(|glyph| glyph.indic.position >= P::Base)
        .unwrap_or(end);
    if base > 0
        && ((base < end && glyphs[base].indic.position > P::Base)
            || (base == end && glyphs[base - 1].indic.is(C::Zwj)))
    {
        base -= 1;
    }
    if base < end {
        while base > 0 && (glyphs[base].indic.is(C::Nukta) || glyphs[base].indic.is(C::Halant)) {
            base -= 1;
        }
    }

    // Short i: after the last visible halant before the base,
    // otherwise it stays at the start.
    if end > 1 && base > 0 {
        let mut target = if base == end {
            base.saturating_sub(2)
        } else {
            base - 1
        };
        loop {
            while target > 0
                && !(glyphs[target].indic.is(C::Matra) || glyphs[target].indic.is(C::Halant))
            {
                target -= 1;
            }
            let glyph = glyphs[target].indic;
            if !glyph.is(C::Halant) || glyph.position == P::PreMatra {
                target = 0;
            } else if target > 0
                && glyphs
                    .get(target + 1)
                    .is_some_and(|next| next.indic.category == C::Zwj)
            {
                target -= 1;
                continue;
            }
            break;
        }
        if target > 0 && glyphs[target].indic.position != P::PreMatra {
            for index in (0..target).rev() {
                if glyphs[index].indic.position == P::PreMatra {
                    if index < base && base <= target {
                        base -= 1;
                    }
                    glyphs[index..=target].rotate_left(1);
                    target -= 1;
                }
            }
        }
    }

    // Reph: after the first visible halant before the base,
    // otherwise at the end, before the syllable modifiers.
    if end > 1 && glyphs[0].indic.position == P::Reph && glyphs[0].indic.is_reph() {
        let halant = (1..base).find(|&index| glyphs[index].indic.is(C::Halant));
        let target = if let Some(halant) = halant {
            halant + usize::from(halant + 1 < base && glyphs[halant + 1].indic.is_joiner())
        } else {
            let last = glyphs
                .iter()
                .rposition(|glyph| glyph.indic.position != P::Modifier)
                .unwrap_or(0);
            // Stay next to a matra that carries the halant.
            let matras = if glyphs[last].indic.is(C::Halant) {
                glyphs[(base + 1).min(last)..last]
                    .iter()
                    .filter(|glyph| glyph.indic.category == C::Matra)
                    .count()
            } else {
                0
            };
            last.saturating_sub(matras)
        };
        glyphs[..=target].rotate_left(1);
    }
}
