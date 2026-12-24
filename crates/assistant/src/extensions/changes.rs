//! What a change does to the data the owner has, read by comparing two files: the one before and
//! the one made ready. A new version deleted a stored operation while its card said that the data
//! stayed (trial of 2026-12-23): the sentences come from the rows, never from what a program says.

use std::collections::HashMap;
use std::path::Path;

use assistant_api::extension::{DataChange, DataEffect};
use assistant_core::display::{number, words};
use assistant_core::time::zone::Zone;
use rusqlite::types::Value as Cell;

use super::data::{Data, Table};

/// The rows of a table shown under a sentence that counts them all.
const SAMPLE: usize = 5;
/// A larger table is not compared: its rows are held in memory twice. The card says so.
const COMPARED: i64 = 100_000;
/// The characters of one value, and of one row, on a card.
const VALUE: usize = 80;
const ROW: usize = 400;

/// What happens to some rows, a column or a table.
struct Found {
    /// What goes is said first, then what changes, then what comes.
    rank: u8,
    change: DataChange,
    /// All it is about, for the digest: a card shows some of the rows, and answers for all.
    whole: Vec<String>,
    /// It says a number of his rows or values.
    counted: bool,
}

/// The changes from the data at `before` to the data at `after`.
pub(super) struct Compared(Vec<Found>);

/// « 1 ligne », « 12 lignes ».
pub(super) fn lines(count: i64) -> String {
    counted(count, "ligne")
}

fn counted(count: i64, word: &str) -> String {
    let end = if count > 1 { "s" } else { "" };
    format!("{count} {word}{end}")
}

/// The same value written twice: 5 and 5.0 are one, 5 and « 5 » are not.
fn same(cell: &Cell) -> String {
    match cell {
        Cell::Null => "n".to_owned(),
        Cell::Integer(value) => format!("i{value}"),
        Cell::Real(value) if value.fract() == 0.0 && value.abs() < 9e15 => {
            format!("i{}", *value as i64)
        }
        Cell::Real(value) => format!("r{value}"),
        Cell::Text(text) => format!("t{text}"),
        Cell::Blob(bytes) => format!("b{}", hex::encode(bytes)),
    }
}

fn shown(cell: &Cell, zone: &dyn Zone) -> String {
    let text = match cell {
        Cell::Null => "vide".to_owned(),
        Cell::Integer(value) => value.to_string(),
        Cell::Real(value) => number(*value, None),
        Cell::Text(text) => words(text, zone),
        Cell::Blob(bytes) => format!("{} octets", bytes.len()),
    };
    one_line(&text, VALUE)
}

/// A value or a name on one line, so that it never looks like another sentence of the card.
fn one_line(text: &str, most: usize) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    shorter(&words.join(" "), most)
}

fn shorter(text: &str, most: usize) -> String {
    if text.chars().count() <= most {
        return text.to_owned();
    }
    text.chars().take(most).chain(['…']).collect()
}

/// Two tables of one name, and how their columns meet.
struct Pair<'a> {
    before: &'a Table,
    after: &'a Table,
    /// Where each column that stays is, before and after.
    common: Vec<(usize, usize)>,
    zone: &'a dyn Zone,
}

impl Pair<'_> {
    /// `row` as the card shows it, what changes first when `to` is what it becomes.
    fn row(&self, row: &[Cell], to: Option<&[Cell]>) -> String {
        let becomes = |at: usize| {
            let (_, after) = self.common.iter().find(|(before, _)| *before == at)?;
            let to = &to?[*after];
            (same(to) != same(&row[at])).then(|| shown(to, self.zone))
        };
        let (mut first, mut rest) = (Vec::new(), Vec::new());
        for (at, name) in self.before.columns.iter().enumerate() {
            let (name, value) = (one_line(name, VALUE), shown(&row[at], self.zone));
            match becomes(at) {
                Some(to) => first.push(format!("{name} : {value} → {to}")),
                None => rest.push(format!("{name} : {value}")),
            }
        }
        first.append(&mut rest);
        shorter(&first.join(" · "), ROW)
    }

    /// Finds for each row of `left` one of `right` that is the same by `by`, and takes both out.
    fn meet(
        &self,
        left: &mut Vec<usize>,
        right: &mut Vec<usize>,
        by: &[(usize, usize)],
    ) -> Vec<(usize, usize)> {
        let key = |row: &[Cell], at: &dyn Fn(&(usize, usize)) -> usize| -> Vec<String> {
            by.iter().map(|pair| same(&row[at(pair)])).collect()
        };
        let mut there: HashMap<Vec<String>, Vec<usize>> = HashMap::new();
        for at in right.iter().rev() {
            let key = key(&self.after.rows[*at], &|pair| pair.1);
            there.entry(key).or_default().push(*at);
        }
        let mut met = Vec::new();
        left.retain(|at| {
            let key = key(&self.before.rows[*at], &|pair| pair.0);
            match there.get_mut(&key).and_then(Vec::pop) {
                Some(to) => {
                    met.push((*at, to));
                    false
                }
                None => true,
            }
        });
        let taken: std::collections::HashSet<usize> = met.iter().map(|(_, to)| *to).collect();
        right.retain(|at| !taken.contains(at));
        met
    }

    fn compared(&self, name: &str, out: &mut Vec<Found>) {
        let count = |rows: usize| i64::try_from(rows).unwrap_or(i64::MAX);
        for (at, column) in self.before.columns.iter().enumerate() {
            if self.common.iter().any(|(before, _)| *before == at) {
                continue;
            }
            let values: Vec<String> = self
                .before
                .rows
                .iter()
                .filter(|row| row[at] != Cell::Null)
                .map(|row| same(&row[at]))
                .collect();
            let had = match count(values.len()) {
                0 => "elle était vide".to_owned(),
                held => format!("elle avait {}", counted(held, "valeur")),
            };
            out.push(Found {
                rank: 1,
                change: DataChange {
                    text: format!(
                        "« {name} » : la colonne « {} » n’est plus là ; {had}.",
                        one_line(column, VALUE)
                    ),
                    warn: true,
                    ..DataChange::default()
                },
                whole: values,
                counted: true,
            });
        }
        for column in &self.after.columns {
            if !self.before.columns.contains(column) {
                let column = one_line(column, VALUE);
                let text = format!("« {name} » : nouvelle colonne « {column} ».");
                out.push(comes(text));
            }
        }

        let mut left: Vec<usize> = (0..self.before.rows.len()).collect();
        let mut right: Vec<usize> = (0..self.after.rows.len()).collect();
        self.meet(&mut left, &mut right, &self.common);
        let key: Vec<(usize, usize)> = self
            .common
            .iter()
            .filter(|(at, _)| self.before.key.contains(&self.before.columns[*at]))
            .copied()
            .collect();
        let keyed = !key.is_empty()
            && key.len() == self.before.key.len()
            && self.before.key == self.after.key;
        // A step that builds a table again may number its rows anew: said apart, or the card would
        // name as gone a row that is still there.
        let numbered = match key.as_slice() {
            [(at, _)] if keyed && self.common.len() > 1 => {
                let all = &self.before.rows;
                all.iter()
                    .all(|row| matches!(row[*at], Cell::Integer(_)))
                    .then_some(*at)
            }
            _ => None,
        };
        let (mut moved, mut changed) = (Vec::new(), Vec::new());
        if let Some(number) = numbered {
            let content: Vec<(usize, usize)> = self
                .common
                .iter()
                .filter(|(at, _)| *at != number)
                .copied()
                .collect();
            moved = self.meet(&mut left, &mut right, &content);
        }
        if keyed {
            changed = self.meet(&mut left, &mut right, &key);
        }

        let removed = count(left.len());
        if removed > 0 {
            let many = if removed > 1 { "s" } else { "" };
            let apart = if keyed || right.is_empty() {
                ""
            } else {
                " Cette table n’a pas de clé : une ligne modifiée y compte comme retirée puis ajoutée."
            };
            let text = format!("« {name} » : {} retirée{many}.{apart}", lines(removed));
            let rows = left.iter().map(|at| (&self.before.rows[*at], None));
            out.push(self.goes(0, text, rows.collect()));
        }
        for (met, rank, one, all) in [
            (
                &changed,
                2,
                "modifiée ou remplacée",
                "modifiées ou remplacées",
            ),
            (
                &moved,
                3,
                "garde son contenu mais change de numéro",
                "gardent leur contenu mais changent de numéro",
            ),
        ] {
            let of = count(met.len());
            if of > 0 {
                let what = if of > 1 { all } else { one };
                let text = format!("« {name} » : {} {what}.", lines(of));
                let rows = met
                    .iter()
                    .map(|(at, to)| (&self.before.rows[*at], Some(&self.after.rows[*to])));
                out.push(self.goes(rank, text, rows.collect()));
            }
        }
        let added = count(right.len());
        if added > 0 {
            let many = if added > 1 { "s" } else { "" };
            out.push(counts(format!(
                "« {name} » : {} ajoutée{many}.",
                lines(added)
            )));
        }
    }

    /// Rows that go or change, some of them shown.
    fn goes(&self, rank: u8, text: String, rows: Vec<(&Vec<Cell>, Option<&Vec<Cell>>)>) -> Found {
        let more = if rows.len() > SAMPLE {
            format!(" Les {SAMPLE} premières :")
        } else {
            String::new()
        };
        let first = rows.iter().take(SAMPLE);
        Found {
            counted: true,
            rank,
            change: DataChange {
                text: text + &more,
                rows: first
                    .map(|(row, to)| self.row(row, to.map(Vec::as_slice)))
                    .collect(),
                warn: true,
            },
            whole: rows
                .iter()
                .map(|(row, to)| {
                    let all = row.iter().chain(to.iter().flat_map(|to| to.iter()));
                    all.map(|cell| format!("{:?}", same(cell))).collect()
                })
                .collect(),
        }
    }
}

fn comes(text: String) -> Found {
    Found {
        rank: 4,
        change: DataChange {
            text,
            ..DataChange::default()
        },
        whole: Vec::new(),
        counted: false,
    }
}

/// [`comes`] for a sentence that says how many.
fn counts(text: String) -> Found {
    Found {
        counted: true,
        ..comes(text)
    }
}

/// Compares table by table. What cannot be compared is said, never left out.
pub(super) fn compare(before: &Path, after: &Path, zone: &dyn Zone) -> Result<Compared, String> {
    let (mut before, mut after) = (Data::existing(before)?, Data::existing(after)?);
    let (old, new) = (before.counted()?, after.counted()?);
    let mut out = Vec::new();
    for (name, had) in &old {
        let has = new.iter().find(|(known, _)| known == name);
        let title = one_line(name, VALUE);
        let too_many = *had > COMPARED || has.is_some_and(|(_, has)| *has > COMPARED);
        let read = if too_many {
            Err("C’est trop pour Bosco, qui ne les a pas comparées")
        } else {
            let was = before.table(name);
            let is = has.map_or_else(|| Ok(Table::default()), |_| after.table(name));
            was.and_then(|was| Ok((was, is?))).map_err(|why| {
                tracing::warn!(why, "a table of an extension could not be compared");
                "Bosco n’a pas pu les lire toutes, et ne les a pas comparées"
            })
        };
        let (was, is) = match read {
            Ok(both) => both,
            Err(why) => {
                let now = has.map_or_else(
                    || "elle n’est plus là ensuite".to_owned(),
                    |(_, has)| format!("{} ensuite", lines(*has)),
                );
                let mut found = comes(format!(
                    "« {title} » : {} aujourd’hui, {now}. {why} : des lignes peuvent être retirées ou modifiées.",
                    lines(*had)
                ));
                found.rank = 1;
                found.change.warn = true;
                out.push(found);
                continue;
            }
        };
        let place = |column: &String| is.columns.iter().position(|known| known == column);
        let pair = Pair {
            before: &was,
            after: &is,
            common: was
                .columns
                .iter()
                .enumerate()
                .filter_map(|(at, column)| Some((at, place(column)?)))
                .collect(),
            zone,
        };
        if has.is_some() {
            pair.compared(&title, &mut out);
        } else {
            let held = match had {
                0 => "elle était vide".to_owned(),
                had => format!("elle avait {}", lines(*had)),
            };
            let text = format!("La table « {title} » n’est plus là ; {held}.");
            let rows = was.rows.iter().map(|row| (row, None)).collect();
            out.push(pair.goes(0, text, rows));
        }
    }
    for (name, has) in &new {
        if !old.iter().any(|(known, _)| known == name) {
            let held = match has {
                0 => "vide".to_owned(),
                has => format!("avec {}", lines(*has)),
            };
            let title = one_line(name, VALUE);
            out.push(counts(format!("Nouvelle table « {title} », {held}.")));
        }
    }
    out.sort_by_key(|found| found.rank);
    Ok(Compared(out))
}

impl Compared {
    /// Both hold the same tables and the same rows.
    pub(super) fn nothing(&self) -> bool {
        self.0.is_empty()
    }

    /// What the card of a new version says.
    pub(super) fn of_a_change(self) -> DataEffect {
        let kept = "Une copie de vos données d’avant ce changement est gardée.";
        let mut said = Vec::new();
        if !self.0.iter().any(|found| found.change.warn) {
            said.push("L’installation ne retire ni ne modifie aucune ligne.".to_owned());
        }
        self.effect(
            "Ce que cette version change dans vos données",
            said.into_iter().map(comes).collect(),
            Some(kept),
        )
    }

    /// What the card of a return says, to the copy of the day `copied`.
    pub(super) fn of_a_return(self, copied: &str, zone: &dyn Zone) -> DataEffect {
        let mut first = comes(format!(
            "Cette version ne connaît pas la forme actuelle des données : elles reviennent à leur copie du {}. Les données d’aujourd’hui sont mises de côté, pas effacées.",
            words(copied, zone)
        ));
        first.change.warn = true;
        self.effect(
            "Ce que ce retour change pour vos données",
            vec![first],
            None,
        )
    }

    fn effect(self, title: &str, first: Vec<Found>, last: Option<&str>) -> DataEffect {
        use sha2::Digest;
        let last = last.map(|text| comes(text.to_owned()));
        let all: Vec<Found> = first.into_iter().chain(self.0).chain(last).collect();
        // What he loses and every count of his rows is compared again, not only the losses: a step
        // that copies his rows into a new table says how many, and a row added since would make
        // that false (2026-12-23).
        let held = |found: &&Found| found.change.warn || found.counted;
        let mut digest = sha2::Sha256::new();
        for found in all.iter().filter(held) {
            let mut whole: Vec<&String> = found.whole.iter().collect();
            whole.sort();
            digest.update(format!("{:?} {whole:?}\n", found.change.text));
        }
        // None of these: whatever he adds meanwhile, the card stays true.
        let holds = all.iter().any(|found| held(&found));
        DataEffect {
            title: title.to_owned(),
            digest: holds.then(|| hex::encode(digest.finalize())),
            changes: all.into_iter().map(|found| found.change).collect(),
        }
    }
}

/// What the card of a first version says of the rows its own schema brings: they were read nowhere.
pub(super) fn seeds(tables: &[(String, i64)]) -> Option<DataEffect> {
    let changes: Vec<DataChange> = tables
        .iter()
        .filter(|(_, rows)| *rows > 0)
        .map(|(name, rows)| {
            let (written, read) = if *rows > 1 {
                ("écrites", "lues")
            } else {
                ("écrite", "lue")
            };
            DataChange {
                text: format!(
                    "« {} » : {}, {written} par le programme et non {read} chez vous.",
                    one_line(name, VALUE),
                    lines(*rows)
                ),
                ..DataChange::default()
            }
        })
        .collect();
    (!changes.is_empty()).then(|| DataEffect {
        title: "Des lignes viennent du programme lui-même".to_owned(),
        changes,
        digest: None,
    })
}

/// What the card of a removal says: `aside` is where data kept aside goes.
pub(super) fn removal(aside: &Path) -> DataEffect {
    let change = |text: String, warn| DataChange {
        text,
        warn,
        ..DataChange::default()
    };
    DataEffect {
        title: "Ce que deviennent ses données".to_owned(),
        changes: vec![
            change(
                format!(
                    "Gardées de côté, elles vont dans le dossier {} de la machine de Bosco. Bosco ne sait pas encore les montrer ni les remettre en service : téléchargez-les d’abord, dans « Gérer cette extension », si vous voulez les relire.",
                    aside.display()
                ),
                true,
            ),
            change(
                "Effacées, elles disparaissent pour de bon ; seules les sauvegardes déjà faites les gardent."
                    .to_owned(),
                true,
            ),
        ],
        digest: None,
    }
}
