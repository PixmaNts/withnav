//! `schema.sql`: numbered steps, each applied once to the owner's data and never changed after.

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
    for step in &mut steps {
        *step = step.trim().to_owned();
    }
    Ok(steps)
}
