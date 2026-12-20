//! Generate UAX #14 auxiliary sets from the vendored Unicode 15.0 data.
//! Run: rustc --edition 2024 scripts/gen_line_break_sets.rs -o /tmp/gen-line-break
//!      /tmp/gen-line-break > lib/src/typography/line_break_marks.rs

use std::collections::BTreeSet;
use std::fs;

fn ranges(values: &BTreeSet<u32>) -> Vec<(u32, u32)> {
    let mut result: Vec<(u32, u32)> = Vec::new();
    for &value in values {
        if let Some(last) = result.last_mut()
            && last.1 + 1 == value
        {
            last.1 = value;
        } else {
            result.push((value, value));
        }
    }
    result
}

fn print_set(name: &str, values: &BTreeSet<u32>) {
    println!("#[rustfmt::skip]");
    println!("const {name}: &[(u32, u32)] = &[");
    for (start, end) in ranges(values) {
        println!("    (0x{start:X}, 0x{end:X}),");
    }
    println!("];");
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = "scripts/ucd/15.0.0";
    let mut assigned = BTreeSet::new();
    let mut marks = BTreeSet::new();
    let mut first = None;
    for line in fs::read_to_string(format!("{root}/UnicodeData.txt"))?.lines() {
        let fields: Vec<_> = line.split(';').collect();
        let cp = u32::from_str_radix(fields[0], 16)?;
        if fields[1].ends_with(", First>") {
            first = Some(cp);
        } else if fields[1].ends_with(", Last>") {
            assigned.extend(first.take().ok_or("missing range start")?..=cp);
        } else {
            assigned.insert(cp);
            if matches!(fields[2], "Mn" | "Mc") {
                marks.insert(cp);
            }
        }
    }
    let mut future_emoji = BTreeSet::new();
    for line in fs::read_to_string(format!("{root}/emoji-data.txt"))?.lines() {
        let body = line.split('#').next().unwrap_or("").trim();
        let Some((range, property)) = body.split_once(';') else {
            continue;
        };
        if property.trim() != "Extended_Pictographic" {
            continue;
        }
        let mut endpoints = range.trim().split("..");
        let start = u32::from_str_radix(endpoints.next().ok_or("missing start")?, 16)?;
        let end = endpoints
            .next()
            .map(|s| u32::from_str_radix(s, 16))
            .transpose()?
            .unwrap_or(start);
        future_emoji.extend((start..=end).filter(|cp| !assigned.contains(cp)));
    }
    println!("// Unicode 15.0.0 General_Category Mn and Mc, from UnicodeData.txt.");
    print_set("MARKS", &marks);
    println!("// Unicode 15.0 Extended_Pictographic intersected with unassigned scalars.");
    print_set("FUTURE_EMOJI", &future_emoji);
    Ok(())
}
