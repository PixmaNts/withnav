//! Figures, dates and instants as they are read in French. The page writes them the same way
//! (`display/values.ts`); `values.json` holds the cases both are tested on.

use crate::time::zone::{Zone, to_local};
use ::time::{Date, Month, OffsetDateTime, format_description::well_known::Rfc3339};

/// Between groups of three digits, as browsers write French numbers.
const THIN: char = '\u{202f}';
/// Between a number and its unit, which a line break must not part.
const HARD: char = '\u{a0}';

/// `value` with its unit: « 1 008,40 € », « 7 h 11 », « 8,9 kg ». Rounded to the nearest from the
/// exact value held, a tie to the even digit, so that Rust and a browser agree; a value that is not
/// zero is never written as zero.
pub fn number(value: f64, unit: Option<&str>) -> String {
    match unit {
        Some("h") => hours(value),
        Some("€" | "EUR") => {
            let places = if value.fract() == 0.0 { 0 } else { 2 };
            format!("{}{HARD}€", decimal(value, places, true))
        }
        Some(unit) => format!("{}{HARD}{unit}", plain(value, true)),
        // Without a unit, a number of four digits may be a year.
        None => plain(value, value.abs() >= 10_000.0),
    }
}

fn plain(value: f64, grouped: bool) -> String {
    let places = if value.abs() >= 0.01 { 3 } else { 6 };
    let text = decimal(value, places, grouped);
    if text.contains(',') {
        text.trim_end_matches('0').trim_end_matches(',').to_owned()
    } else {
        text
    }
}

/// The most decimals given to a small value before it is only said to be smaller.
const FINEST: usize = 12;

fn decimal(value: f64, places: usize, grouped: bool) -> String {
    let written = |places: usize| format!("{:.places$}", value.abs());
    let zero = |text: &str| text.bytes().all(|b| matches!(b, b'0' | b'.'));
    let sign = if value < 0.0 { "-" } else { "" };
    // As many decimals as it takes for a value that is not zero to show.
    let shown = (places..=FINEST.max(places))
        .map(written)
        .find(|text| value == 0.0 || !zero(text));
    let Some(text) = shown else {
        let least = if value < 0.0 { "> -" } else { "< " };
        return format!("{least}0,{}1", "0".repeat(FINEST - 1));
    };
    let (whole, rest) = text.split_once('.').unwrap_or((&text, ""));
    let mut out = String::from(sign);
    for (index, digit) in whole.chars().enumerate() {
        if grouped && index > 0 && (whole.len() - index).is_multiple_of(3) {
            out.push(THIN);
        }
        out.push(digit);
    }
    if !rest.is_empty() {
        out.push(',');
        out.push_str(rest);
    }
    out
}

/// A duration in hours, in hours and minutes: nobody reads « 7,18 h ».
fn hours(value: f64) -> String {
    let minutes = (value.abs() * 60.0).round();
    if minutes == 0.0 && value != 0.0 {
        let least = if value < 0.0 { "> -" } else { "< " };
        return format!("{least}1{HARD}min");
    }
    let (hours, rest) = ((minutes / 60.0).floor(), minutes % 60.0);
    let sign = if value < 0.0 { "-" } else { "" };
    match (hours == 0.0, rest == 0.0) {
        (true, false) => format!("{sign}{rest}{HARD}min"),
        (_, true) => format!("{sign}{}{HARD}h", plain(hours, true)),
        _ => format!("{sign}{}{HARD}h{HARD}{rest:02}", plain(hours, true)),
    }
}

/// The reads of Bosco's own engine.
pub const OWN_READS: [&str; 6] = [
    "tasks_read",
    "workflows_read",
    "runs_read",
    "questions_read",
    "reminders_read",
    "scheduled_tasks_read",
];

/// The fields of those reads under which the names are no longer Bosco's: what a task, a step or
/// a definition carries.
pub(super) const CARRIED: [&str; 9] = [
    "data",
    "result",
    "waiting_for",
    "definition",
    "input",
    "inputs",
    "value",
    "request",
    "waiting_pairs",
];

/// A field of Bosco's own reads, for the owner; `None` keeps the name as it is.
pub(super) fn field_name(field: &str) -> Option<&'static str> {
    Some(match field {
        "acknowledged_at" => "lu le",
        "active_version" => "version active",
        "affected_readers" => "lecteurs concernés",
        "after" => "dépend de",
        "answer" => "réponse",
        "answered_at" => "répondu le",
        "assignee" => "responsable",
        "at" => "à",
        "attempt" => "essai",
        "auto_start" => "démarrage automatique",
        "base_definition" => "définition actuelle",
        "base_sentence" => "phrase actuelle",
        "base_version" => "version actuelle",
        "binding" => "empreinte de la question",
        "block_reason" => "raison du blocage",
        "board_start" => "rang de démarrage",
        "call_id" => "identifiant d’appel",
        "cancel_requested" => "annulation demandée",
        "question_id" => "question",
        "cases" => "cas de test",
        "catch_up" => "rattrapage",
        "category" => "catégorie",
        "change" => "changement",
        "change_id" => "changement",
        "class" => "classe",
        "clock" => "horloge",
        "code" => "code",
        "conversation" => "conversation",
        "count" => "nombre",
        "created_at" => "créé le",
        "created_by" => "créé par",
        "creator" => "créateur",
        "cron" => "planification",
        "data" => "données",
        "decision" => "décision",
        "definition" => "définition",
        "definition_hash" => "empreinte de la définition",
        "definition_version" => "version",
        "description" => "description",
        "detail_erased" => "détail effacé",
        "detail_erased_at" => "détail effacé le",
        "display" => "affichage",
        "display_id" => "affichage",
        "does" => "ce qu’elle fait",
        "due_at" => "échéance",
        "duration_ms" => "durée en millisecondes",
        "edges" => "liens",
        "effects" => "effets",
        "event_kind" => "déclencheur",
        "every_minutes" => "intervalle en minutes",
        "evidence" => "preuves",
        "expected" => "attendu",
        "expires_at" => "expiration",
        "expression" => "expression cron",
        "failed" => "échoués",
        "failure" => "échec",
        "failure_cause" => "cause de l’échec",
        "failure_streak" => "échecs de suite",
        "finished_at" => "fini le",
        "fired_at" => "sonné le",
        "from" => "de",
        "goal" => "objectif",
        "got" => "obtenu",
        "graph" => "schéma",
        "id" => "identifiant",
        "incident_id" => "incident",
        "incident_task_id" => "tâche d’incident",
        "index" => "numéro",
        "input_tokens" => "jetons en entrée",
        "interruption" => "interruption",
        "iteration" => "tour",
        "kind" => "type",
        "label" => "libellé",
        "last" => "dernier départ",
        "last_fired_at" => "dernier passage",
        "last_key" => "dernière clé",
        "last_run_id" => "dernière exécution",
        "last_run_state" => "état de la dernière exécution",
        "last_task" => "dernière tâche",
        "mismatches" => "écarts",
        "scheduled_tasks" => "tâches programmées",
        "mode" => "mode",
        "more" => "suite",
        "name" => "nom",
        "needed_rule" => "règle manquante",
        "next" => "prochain départ",
        "next_due_at" => "prochaine échéance",
        "node_id" => "étape",
        "nothing_found" => "rien trouvé",
        "unanswered" => "sans réponse",
        "nodes" => "étapes",
        "occurred_at" => "survenu le",
        "occurrences" => "nombre de fois",
        "options" => "choix",
        "outcome" => "issue",
        "output_tokens" => "jetons en sortie",
        "outputs" => "sorties",
        "owner_done" => "attente de votre tâche",
        "parent_id" => "tâche parente",
        "partial" => "partiels",
        "passed" => "réussis",
        "path" => "chemin",
        "persona" => "persona",
        "problem" => "problème",
        "by_hand" => "lancée à la main",
        "reading_tools" => "outils qui ne font que lire",
        "proposed_hash" => "empreinte proposée",
        "provenance" => "provenance",
        "ran_at" => "testé le",
        "reason" => "raison",
        "replaced_by" => "remplacée par",
        "request" => "demande",
        "required_rights" => "droits requis",
        "result" => "résultat",
        "result_request" => "résultat demandé",
        "agent" => "agent extérieur",
        "retired" => "retiré",
        "revision" => "révision",
        "right_withdrawn" => "droit retiré",
        "rights_delta" => "changement de droits",
        "run_id" => "exécution",
        "run_state" => "état de l’exécution",
        "schedule" => "horaire",
        "seen" => "déjà vus",
        "sentence" => "phrase",
        "summary" => "résumé",
        "proposal" => "proposition",
        "set" => "ensemble",
        "source_label" => "source",
        "stalled" => "bloquée",
        "started_by" => "démarrée par",
        "starts" => "départs",
        "state" => "état",
        "step" => "étape",
        "steps" => "étapes",
        "steps_truncated" => "étapes coupées",
        "subject" => "sujet",
        "subscriptions" => "événements suivis",
        "client" => "répondu depuis",
        "target" => "cible",
        "target_id" => "cible",
        "target_kind" => "type de cible",
        "task_id" => "tâche",
        "test_report" => "rapport de test",
        "text_truncated" => "texte coupé",
        "reminder_id" => "rappel",
        "extension" => "extension",
        "text" => "texte",
        "reminders" => "rappels",
        "timezone" => "fuseau horaire",
        "title" => "titre",
        "to" => "vers",
        "today" => "aujourd’hui",
        "tool" => "outil",
        "triggering_time" => "déclenché le",
        "truncated" => "coupé",
        "uncertain_calls" => "appels incertains",
        "unread_firings" => "rappels non lus",
        "value" => "valeur",
        "usage" => "consommation",
        "verdict" => "verdict",
        "version" => "version",
        "wait_reason" => "raison de l’attente",
        "waiting" => "en attente",
        "waiting_for" => "ce qui est attendu",
        "waiting_pairs" => "réponses attendues",
        "wake_reason" => "raison du réveil",
        "warnings" => "avertissements",
        "withdrawal" => "retrait",
        "withdrawn_at" => "retiré le",
        "withdrawn_rights" => "droits retirés",
        "workflow" => "workflow",
        "workflow_id" => "workflow",
        _ => return None,
    })
}

/// What a tool reads, for the owner: `tasks_read` is « vos tâches », and the tool `totals` of the
/// server `budget` « totals (budget) ». The page says the same (`toolName` in `values.ts`).
pub fn tool_name(tool: &str) -> String {
    let known = match tool {
        "tasks_read" => "vos tâches",
        "workflows_read" => "vos workflows",
        "runs_read" => "les passages de vos workflows",
        "questions_read" => "vos questions et propositions",
        "reminders_read" => "vos rappels",
        "scheduled_tasks_read" => "vos tâches programmées",
        "read" | "grep" | "glob" => "vos fichiers",
        "fetch" => "le web",
        _ => {
            let server = tool
                .strip_prefix("mcp__")
                .and_then(|rest| rest.split_once("__"));
            return server.map_or_else(
                || tool.to_owned(),
                |(server, tool)| format!("{tool} ({server})"),
            );
        }
    };
    known.to_owned()
}

/// Who gave a block of an answer. `named`: the model chose its names; `unit`: it has a unit, which
/// is always the model's, also in an answer read again without it.
pub fn origin(read: Option<&str>, named: bool, unit: bool) -> String {
    match read.map(tool_name) {
        // Not « écrit » : a figure may come from an answer Bosco cannot vouch for.
        None => "donné par le modèle, non vérifié par Bosco".to_owned(),
        Some(read) => {
            let (read_by, given) = match (named, unit) {
                (true, true) => ("valeurs lues", " ; noms et unités donnés par le modèle"),
                (true, false) => ("valeurs lues", " ; noms donnés par le modèle"),
                (false, true) => ("valeurs et noms lus", " ; unités données par le modèle"),
                (false, false) => ("valeurs et noms lus", ""),
            };
            format!("{read_by} par Bosco : {read}{given}")
        }
    }
}

const MONTHS: [&str; 12] = [
    "janvier",
    "février",
    "mars",
    "avril",
    "mai",
    "juin",
    "juillet",
    "août",
    "septembre",
    "octobre",
    "novembre",
    "décembre",
];

fn day(date: Date) -> String {
    let first = if date.day() == 1 { "er" } else { "" };
    format!(
        "{}{first} {} {}",
        date.day(),
        MONTHS[usize::from(u8::from(date.month())) - 1],
        date.year()
    )
}

/// An instant on the clock it carries: « 24 décembre 2026 à 19:05 ».
pub fn instant(at: OffsetDateTime) -> String {
    format!("{} à {:02}:{:02}", day(at.date()), at.hour(), at.minute())
}

/// `text`, or the month, day or instant it is when it is nothing else, on the clock of `zone`.
pub fn words(text: &str, zone: &dyn Zone) -> String {
    if let Some(date) = calendar_day(text) {
        return day(date);
    }
    if let Some(month) = calendar_month(text) {
        return month;
    }
    // A bare day is no instant, and anything shorter is not one either.
    // A leap second has no instant a browser knows, and stays as written like any impossible date.
    if text.len() >= 20
        && text
            .get(10..11)
            .is_some_and(|t| t.eq_ignore_ascii_case("t"))
        && text.get(17..19) != Some("60")
        && let Some(local) = OffsetDateTime::parse(text, &Rfc3339)
            .ok()
            .and_then(|at| to_local(at, zone).ok())
    {
        return instant(local);
    }
    text.to_owned()
}

/// The month `text` writes as `YYYY-MM`, « novembre 2026 », in the years an owner lives in: a
/// reference such as « 1212-12 » stays one.
fn calendar_month(text: &str) -> Option<String> {
    let (year, month) = text.split_once('-').filter(|_| text.len() == 7)?;
    let digits = |text: &str| text.bytes().all(|b| b.is_ascii_digit());
    let known = digits(year) && digits(month) && (year.starts_with("19") || year.starts_with("20"));
    let at: usize = month.parse().ok().filter(|_| known)?;
    Some(format!("{} {year}", MONTHS.get(at.checked_sub(1)?)?))
}

/// `text` with each day and month written inside it said in French: a program keeps « 2026-11 »
/// and puts it in its sentences, where the page read it as it was (2026-12-23). A text that is one
/// date alone stays, for [`words`] writes it; so does what is part of a reference or an address.
pub fn dated(text: &str) -> String {
    let part = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_' | '/' | '.' | ':');
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(part) {
        let length = rest[start..]
            .find(|c| !part(c))
            .unwrap_or(rest.len() - start);
        let (word, after) = rest[start..].split_at(length);
        out.push_str(&rest[..start]);
        // The point that ends a sentence, or the colon after a date, is not part of it.
        let date = word.trim_end_matches(['.', ':']);
        match calendar_day(date).map(day).or_else(|| calendar_month(date)) {
            Some(said) if date.len() < text.len() => {
                out.push_str(&said);
                out.push_str(&word[date.len()..]);
            }
            _ => out.push_str(word),
        }
        rest = after;
    }
    out + rest
}

/// Whether `text` is a month, a day or an instant and nothing else.
pub(super) fn is_date(text: &str) -> bool {
    calendar_day(text).is_some()
        || calendar_month(text).is_some()
        || OffsetDateTime::parse(text, &Rfc3339).is_ok()
}

/// The day `text` writes as `YYYY-MM-DD`, when it writes nothing else.
fn calendar_day(text: &str) -> Option<Date> {
    let bytes = text.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    let part = |range| -> Option<u16> {
        let digits: &str = text.get(range)?;
        digits
            .bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| digits.parse().ok())?
    };
    let month = Month::try_from(u8::try_from(part(5..7)?).ok()?).ok()?;
    Date::from_calendar_date(part(0..4)?.into(), month, u8::try_from(part(8..10)?).ok()?).ok()
}

/// A character that shows nothing, or changes how its neighbours read.
pub(super) fn hidden(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}')
}

/// A character that puts nothing on the screen by itself: two texts differing only by one would
/// read alike.
pub fn invisible(c: char) -> bool {
    matches!(c,
        '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}'
        | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
        | '\u{2060}'..='\u{206f}' | '\u{2800}' | '\u{3164}' | '\u{feff}' | '\u{ffa0}'
        | '\u{fff0}'..='\u{fffb}' | '\u{1bca0}'..='\u{1bca3}' | '\u{1d173}'..='\u{1d17a}'
        // The selectors choose the drawing of the character before them, or do nothing.
        | '\u{fe00}'..='\u{fe0f}' | '\u{e0000}'..='\u{e0fff}')
}

/// `text` as it is about to leave, written so that no two texts read the same: what shows nothing is
/// written out by its code, and so are the marks of that writing, the spaces a reader cannot count
/// (at an end of a line, repeated, or other than the plain one) and the line breaks at either end.
pub fn exact(text: &str) -> String {
    let all: Vec<char> = text.chars().collect();
    let first = all.iter().position(|c| *c != '\n').unwrap_or(all.len());
    let last = all.iter().rposition(|c| *c != '\n').map_or(0, |at| at + 1);
    let edge = |c: Option<&char>| c.is_none_or(|c| matches!(c, ' ' | '\n'));
    let mut out = String::with_capacity(text.len());
    for (at, &c) in all.iter().enumerate() {
        let written = match c {
            '\n' => at < first || at >= last,
            ' ' => edge(at.checked_sub(1).and_then(|at| all.get(at))) || edge(all.get(at + 1)),
            '⟨' | '⟩' => true,
            c => c.is_whitespace() || c.is_control() || invisible(c),
        };
        if written {
            out.push_str(&format!("⟨U+{:04X}⟩", u32::from(c)));
        } else {
            out.push(c);
        }
    }
    out
}

/// `text` with each such character written out (« ⟨U+202E⟩ »), for the sentences of a card: what a
/// definition holds and does not show is part of what the owner approves. Line breaks stay.
pub fn visible(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '\n' => "\n".to_owned(),
            c if hidden(c) => format!("⟨U+{:04X}⟩", u32::from(c)),
            c => c.to_string(),
        })
        .collect()
}

/// `value` with every digit it holds: two offers must never read alike.
pub(super) fn exact_number(value: f64) -> String {
    let text = format!("{}", value.abs());
    let (whole, rest) = text.split_once('.').unwrap_or((&text, ""));
    let mut out = String::from(if value < 0.0 { "-" } else { "" });
    let grouped = value.abs() >= 10_000.0;
    for (index, digit) in whole.chars().enumerate() {
        if grouped && index > 0 && (whole.len() - index).is_multiple_of(3) {
            out.push('\u{202f}');
        }
        out.push(digit);
    }
    if !rest.is_empty() {
        out.push(',');
        out.push_str(rest);
    }
    out
}

/// [`words`], an instant keeping its seconds and their fraction, and its offset in the hour a
/// clock goes through twice.
pub(super) fn exact_words(text: &str, zone: &dyn Zone) -> String {
    let said = words(text, zone);
    let Some(at) = (text.len() >= 20 && said != text)
        .then(|| OffsetDateTime::parse(text, &Rfc3339).ok())
        .flatten()
    else {
        return said;
    };
    let Ok(local) = to_local(at, zone) else {
        return said;
    };
    let fraction = text[19..]
        .strip_prefix('.')
        .map(|rest| {
            let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
            digits.trim_end_matches('0').to_owned()
        })
        .unwrap_or_default();
    let mut said = said;
    if local.second() != 0 || !fraction.is_empty() {
        said.push_str(&format!(":{:02}", local.second()));
        if !fraction.is_empty() {
            said.push_str(&format!(",{fraction}"));
        }
    }
    let clock = |t: OffsetDateTime| (t.date(), t.hour(), t.minute(), t.second());
    let twice = [-1, 1].iter().any(|hours| {
        to_local(at + time::Duration::hours(*hours), zone)
            .is_ok_and(|other| clock(other) == clock(local))
    });
    if twice {
        let minutes = local.offset().whole_minutes();
        said.push_str(&format!(
            " (UTC{}{:02}:{:02})",
            if minutes < 0 { '-' } else { '+' },
            minutes.abs() / 60,
            minutes.abs() % 60
        ));
    }
    said
}
