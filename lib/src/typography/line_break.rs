//! Unicode 15.0 line break opportunities (UAX #14, revision 49).
//! Uses the numeric tailoring in section 8.2, example 7, as in LineBreakTest.

use super::unicode_props::{
    EastAsianWidth, LineBreakClass as L, east_asian_width, line_break_class,
};

include!("line_break_marks.rs");

fn mark(c: char) -> bool {
    let n = c as u32;
    let i = MARKS.partition_point(|&(_, end)| end < n);
    MARKS.get(i).is_some_and(|&(start, _)| start <= n)
}

fn future_emoji(c: char) -> bool {
    let n = c as u32;
    let i = FUTURE_EMOJI.partition_point(|&(_, end)| end < n);
    FUTURE_EMOJI.get(i).is_some_and(|&(start, _)| start <= n)
}

fn hard(c: L) -> bool {
    matches!(c, L::BK | L::CR | L::LF | L::NL)
}

fn alphabet(c: L) -> bool {
    matches!(c, L::AL | L::HL)
}

fn hangul(c: L) -> bool {
    matches!(c, L::JL | L::JV | L::JT | L::H2 | L::H3)
}

#[derive(Clone, Copy)]
struct Token {
    byte: usize,
    ch: char,
    class: L,
    last_raw: L,
}

fn resolve(c: char, class: L) -> L {
    match class {
        L::AI | L::SG | L::XX => L::AL,
        L::SA if mark(c) => L::CM,
        L::SA => L::AL,
        L::CJ => L::NS,
        other => other,
    }
}

/// Returns byte offsets where a line may end, including end of text.
/// These are opportunities only. Layout chooses among them using actual advances.
pub(super) fn opportunities(text: &str) -> Vec<usize> {
    let mut tokens: Vec<Token> = Vec::new();
    for (byte, ch) in text.char_indices() {
        let raw = resolve(ch, line_break_class(ch));
        if matches!(raw, L::CM | L::ZWJ) {
            if let Some(last) = tokens.last_mut()
                && !hard(last.class)
                && !matches!(last.class, L::SP | L::ZW)
            {
                last.last_raw = raw;
                continue;
            }
            tokens.push(Token {
                byte,
                ch,
                class: L::AL,
                last_raw: raw,
            });
        } else {
            tokens.push(Token {
                byte,
                ch,
                class: raw,
                last_raw: raw,
            });
        }
    }
    let mut out = Vec::new();
    let mut ri_count = 0usize;
    let mut non_space = None;
    let mut number = false;
    for i in 1..tokens.len() {
        let a = tokens[i - 1].class;
        if a == L::RI {
            ri_count += 1;
        } else {
            ri_count = 0;
        }
        if a != L::SP {
            non_space = Some(a);
        }
        // A numeric suffix may contain separators after its first digit.
        number = a == L::NU || (number && matches!(a, L::SY | L::IS));
        let b = tokens[i].class;
        let prev_raw = tokens[i - 1].last_raw;
        let next = tokens.get(i + 1).map(|t| t.class);
        let before = i.checked_sub(2).map(|j| tokens[j].class);
        let east = |c| {
            matches!(
                east_asian_width(c),
                EastAsianWidth::F | EastAsianWidth::W | EastAsianWidth::H
            )
        };
        let allowed = 'rules: {
            if a == L::CR && b == L::LF {
                break 'rules false;
            }
            // LB5
            if hard(a) {
                break 'rules true;
            }
            // LB4/5
            if hard(b) || matches!(b, L::SP | L::ZW) {
                break 'rules false;
            }
            // LB6/7
            if non_space == Some(L::ZW) {
                break 'rules true;
            }
            // LB8
            if prev_raw == L::ZWJ {
                break 'rules false;
            }
            // LB8a; LB9 collapsed tokens
            if a == L::WJ || b == L::WJ || a == L::GL {
                break 'rules false;
            }
            // LB11/12
            if b == L::GL && !matches!(a, L::SP | L::BA | L::HY) {
                break 'rules false;
            }
            // LB12a
            if b == L::EX || (a != L::NU && matches!(b, L::CL | L::CP | L::IS | L::SY)) {
                break 'rules false;
            }
            // tailored LB13
            if non_space == Some(L::OP) {
                break 'rules false;
            }
            // LB14
            if non_space == Some(L::QU) && b == L::OP {
                break 'rules false;
            }
            // LB15
            if matches!(non_space, Some(L::CL | L::CP)) && b == L::NS {
                break 'rules false;
            }
            // LB16
            if non_space == Some(L::B2) && b == L::B2 {
                break 'rules false;
            }
            // LB17
            if a == L::SP {
                break 'rules true;
            }
            // LB18
            if a == L::QU || b == L::QU {
                break 'rules false;
            }
            // LB19
            if a == L::CB || b == L::CB {
                break 'rules true;
            }
            // LB20
            if matches!(b, L::BA | L::HY | L::NS) || a == L::BB {
                break 'rules false;
            }
            // LB21
            if before == Some(L::HL) && matches!(a, L::HY | L::BA) {
                break 'rules false;
            }
            // LB21a
            if a == L::SY && b == L::HL || b == L::IN {
                break 'rules false;
            }
            // LB21b/22
            if alphabet(a) && b == L::NU || a == L::NU && alphabet(b) {
                break 'rules false;
            }
            // LB23
            if a == L::PR && matches!(b, L::ID | L::EB | L::EM)
                || matches!(a, L::ID | L::EB | L::EM) && b == L::PO
            {
                break 'rules false;
            }
            // LB23a
            if matches!(a, L::PR | L::PO) && alphabet(b)
                || alphabet(a) && matches!(b, L::PR | L::PO)
            {
                break 'rules false;
            }
            // LB24
            if matches!(a, L::PR | L::PO)
                && (b == L::NU || matches!(b, L::OP | L::HY) && next == Some(L::NU))
                || matches!(a, L::OP | L::HY) && b == L::NU
                || number && matches!(b, L::NU | L::SY | L::IS | L::CL | L::CP)
                || matches!(a, L::CL | L::CP)
                    && matches!(b, L::PR | L::PO)
                    && numeric_before_close(&tokens, i - 1)
                || number && matches!(b, L::PR | L::PO)
            {
                break 'rules false;
            }
            // tailored LB25
            if a == L::JL && matches!(b, L::JL | L::JV | L::H2 | L::H3)
                || matches!(a, L::JV | L::H2) && matches!(b, L::JV | L::JT)
                || matches!(a, L::JT | L::H3) && b == L::JT
            {
                break 'rules false;
            }
            // LB26
            if hangul(a) && b == L::PO || a == L::PR && hangul(b) {
                break 'rules false;
            }
            // LB27
            if alphabet(a) && alphabet(b) || a == L::IS && alphabet(b) {
                break 'rules false;
            }
            // LB28/29
            if (alphabet(a) || a == L::NU) && b == L::OP && !east(tokens[i].ch)
                || a == L::CP && !east(tokens[i - 1].ch) && (alphabet(b) || b == L::NU)
            {
                break 'rules false;
            }
            // LB30
            if a == L::RI && b == L::RI && ri_count % 2 == 1 {
                break 'rules false;
            }
            // LB30a
            if (a == L::EB || future_emoji(tokens[i - 1].ch)) && b == L::EM {
                break 'rules false;
            }
            // LB30b
            true // LB31
        };
        if allowed {
            out.push(tokens[i].byte);
        }
    }
    out.push(text.len());
    out
}

fn numeric_before_close(tokens: &[Token], close: usize) -> bool {
    let mut i = close;
    while i > 0 {
        i -= 1;
        match tokens[i].class {
            L::NU => return true,
            L::SY | L::IS => (),
            _ => return false,
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unicode_line_break_corpus() {
        let data = include_str!("../../../scripts/ucd/15.0.0/LineBreakTest.txt");
        let mut failures = Vec::new();
        let mut count = 0;
        for (line_no, line) in data.lines().enumerate() {
            let body = line.split('#').next().unwrap_or("").trim();
            if body.is_empty() {
                continue;
            }
            let mut text = String::new();
            let mut expected = Vec::new();
            for part in body.split_whitespace() {
                match part {
                    "÷" => expected.push(text.len()),
                    "×" => (),
                    hex => {
                        text.push(char::from_u32(u32::from_str_radix(hex, 16).unwrap()).unwrap())
                    }
                }
            }
            let actual = opportunities(&text);
            if actual != expected && failures.len() < 20 {
                failures.push(format!(
                    "{}: {} expected {:?}, got {:?}",
                    line_no + 1,
                    body,
                    expected,
                    actual
                ));
            }
            count += 1;
        }
        assert!(failures.is_empty(), "{count} records: {failures:#?}");
    }
}
