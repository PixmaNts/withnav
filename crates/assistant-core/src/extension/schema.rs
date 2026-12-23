//! `schema.sql`: numbered steps, each applied once to the owner's data and never changed after.

/// A query that would read SQLite's own clock or chance.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ClockError;

/// SQLite's clock runs in UTC and knows neither the date of a test nor the owner's zone: a page
/// that used it on 23 December 2026 would have dated his evening the day after. The date comes in
/// as a value, from `now()`.
pub fn no_clock(query: &str) -> Result<(), ClockError> {
    let low = query.to_lowercase();
    let bare: String = low.split_whitespace().collect();
    let words = |text: &str, word: &str| {
        text.match_indices(word).any(|(at, _)| {
            let edge = |c: Option<char>| c.is_none_or(|c| !c.is_alphanumeric() && c != '_');
            edge(text[..at].chars().next_back()) && edge(text[at + word.len()..].chars().next())
        })
    };
    let named = [
        "current_date",
        "current_time",
        "current_timestamp",
        "random",
        "randomblob",
    ]
    .iter()
    .any(|word| words(&low, word));
    // A date function without an argument, or a format alone, is the present moment too.
    let empty = [
        "date()",
        "time()",
        "datetime()",
        "julianday()",
        "unixepoch()",
    ]
    .iter()
    .any(|call| bare.contains(call));
    let format_alone = bare.match_indices("strftime(").any(|(at, call)| {
        bare[at + call.len()..]
            .split_once(')')
            .is_some_and(|(inside, _)| !inside.contains(','))
    });
    if named || empty || format_alone || bare.contains("'now'") {
        return Err(ClockError);
    }
    Ok(())
}

/// The steps of a `schema.sql`, in order. An empty file has none: the extension keeps nothing.
pub fn steps(schema: &str) -> Result<Vec<String>, String> {
    let mut steps: Vec<String> = Vec::new();
    for line in schema.lines() {
        if let Some(rest) = line.trim().strip_prefix("-- step ") {
            let number = rest
                .split_whitespace()
                .next()
                .and_then(|word| word.trim_end_matches(':').parse::<usize>().ok())
                .ok_or_else(|| format!("schema.sql: \"{line}\" must be \"-- step <number>\""))?;
            if number != steps.len() + 1 {
                return Err("schema.sql: the steps are numbered 1, 2, 3…".to_owned());
            }
            steps.push(String::new());
        } else if let Some(step) = steps.last_mut() {
            step.push_str(line.trim_end());
            step.push('\n');
        } else if !line.trim().is_empty() && !line.trim().starts_with("--") {
            return Err("schema.sql must begin with the line \"-- step 1\"".to_owned());
        }
    }
    for (at, step) in steps.iter_mut().enumerate() {
        *step = step.trim().to_owned();
        if no_clock(step).is_err() {
            return Err(format!(
                "schema.sql, step {}: SQLite has no clock and no chance here; give the date as a value, from now()",
                at + 1
            ));
        }
    }
    Ok(steps)
}
