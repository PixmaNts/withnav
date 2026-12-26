//! The figure on a card that the owner can compare with what he already knows. The model says where
//! it is and what it is; Bosco finds it in the display it just computed and writes the sentence. A
//! figure found anywhere in the text of a page proved nothing: a day, a count or the same amount
//! with the other sign passed for the total (review of 2026-12-23).

use assistant_api::display::{Block, Display, Scalar};
use assistant_api::extension::Shown;
use assistant_core::display::{dated, number, words};
use assistant_core::time::zone::Zone;
use serde_json::Value;

use super::check::{cut, folded};

/// One figure of a display, where the owner reads it.
#[derive(Clone, Debug, PartialEq)]
struct Figure {
    block: Option<String>,
    /// The column of a table or the series of a chart.
    series: Option<String>,
    item: String,
    /// The words under the title, such as the day a balance is of.
    about: Option<String>,
    unit: Option<String>,
    value: f64,
}

/// A text as the page writes it: « 2026-11 » is « novembre 2026 » there.
fn written(text: &str, zone: &dyn Zone) -> String {
    dated(&words(text, zone))
}

fn text(scalar: &Scalar) -> String {
    match scalar {
        Scalar::Number(value) => number(*value, None),
        Scalar::Text(text) => text.clone(),
    }
}

fn figures(display: &Display) -> Vec<Figure> {
    let mut out = Vec::new();
    for block in &display.blocks {
        match block {
            Block::List(list) => {
                out.extend(list.items.iter().filter_map(|item| match item.value {
                    Some(Scalar::Number(value)) => Some(Figure {
                        block: list.label.clone(),
                        series: None,
                        item: item.title.clone(),
                        about: item.text.clone(),
                        unit: item.unit.clone(),
                        value,
                    }),
                    _ => None,
                }));
            }
            Block::Table(table) => {
                for row in &table.rows {
                    let item = row.first().and_then(Option::as_ref).map(text);
                    for (column, cell) in table.columns.iter().zip(row).skip(1) {
                        if let (Some(item), Some(Scalar::Number(value))) = (&item, cell) {
                            out.push(Figure {
                                block: table.label.clone(),
                                series: Some(column.label.clone()),
                                item: item.clone(),
                                about: None,
                                unit: column.unit.clone(),
                                value: *value,
                            });
                        }
                    }
                }
            }
            Block::Chart(chart) => {
                for series in &chart.series {
                    for (x, value) in chart.x.iter().zip(&series.y) {
                        if let Some(value) = value {
                            out.push(Figure {
                                block: chart.label.clone(),
                                series: Some(series.name.clone()),
                                item: text(x),
                                about: None,
                                unit: chart.unit.clone(),
                                value: *value,
                            });
                        }
                    }
                }
            }
            Block::Text(_) | Block::Drawing(_) => {}
        }
    }
    out
}

const SHAPE: &str = "known_total is {\"view\", \"item\", \"value\", \"unit\"}: the view, the title of the line that holds the figure, the figure as a number with its sign, and its unit; \"block\" (the label of the list, table or chart) and \"series\" (the column) when several lines have that title";

/// Whether a page that reads his files shows a figure he could check.
pub(super) fn checkable(shows: &[Shown]) -> bool {
    shows.iter().any(|show| !figures(&show.display).is_empty())
}

/// The sentence of the figure `said` names among `shows`, or why it is not there.
pub(super) fn sentence(shows: &[Shown], said: &Value, zone: &dyn Zone) -> Result<String, String> {
    // Some models send an object as its JSON text.
    let read = said
        .as_str()
        .and_then(|text| serde_json::from_str::<Value>(text).ok());
    let said = read.as_ref().unwrap_or(said);
    let word = |name: &str| said[name].as_str().map(str::trim).filter(|w| !w.is_empty());
    let (Some(view), Some(item), Some(value)) =
        (word("view"), word("item"), said["value"].as_f64())
    else {
        return Err(SHAPE.to_owned());
    };
    let shown = shows.iter().find(|show| show.view == view);
    let shown = shown.ok_or_else(|| {
        let views: Vec<&str> = shows.iter().map(|show| show.view.as_str()).collect();
        format!(
            "known_total: no view \"{view}\" among those the card shows: {}",
            views.join(", ")
        )
    })?;
    let same = |a: Option<&str>, b: &str| a.is_some_and(|a| folded(a) == folded(b));
    let all = figures(&shown.display);
    let named: Vec<&Figure> = all
        .iter()
        .filter(|figure| {
            same(Some(&figure.item), item)
                || folded(&written(&figure.item, zone)) == folded(&written(item, zone))
        })
        .filter(|figure| word("block").is_none_or(|block| same(figure.block.as_deref(), block)))
        .filter(|figure| word("series").is_none_or(|name| same(figure.series.as_deref(), name)))
        .collect();
    let list = |figures: &[&Figure]| {
        let lines: Vec<String> = figures.iter().map(|figure| describe(figure)).collect();
        cut(&lines.join(" | "), 700)
    };
    if named.is_empty() {
        return Err(format!(
            "known_total: no line \"{item}\" with a figure in \"{view}\" as it opens. Its figures: {}",
            list(&all.iter().collect::<Vec<_>>())
        ));
    }
    let good = |figure: &&Figure| figure.value == value && figure.unit.as_deref() == word("unit");
    let Some(figure) = named.iter().find(|figure| good(figure)) else {
        return Err(format!(
            "known_total says {value} {}, and the page shows: {}",
            word("unit").unwrap_or("without a unit"),
            list(&named)
        ));
    };
    if let Some(other) = named.iter().find(|figure| !good(figure)) {
        return Err(format!(
            "known_total: \"{item}\" is on several lines, for example {}; name the \"block\" or the \"series\"",
            list(&[figure, other])
        ));
    }
    let title = shown.display.title.as_str();
    let place: Vec<&str> = [
        Some(title),
        figure.block.as_deref(),
        figure.series.as_deref(),
    ]
    .into_iter()
    .flatten()
    .filter(|place| !place.is_empty())
    .collect();
    let about = figure.about.as_deref().filter(|about| !about.is_empty());
    let about = about.map_or_else(String::new, |about| format!(", {}", cut(about, 120)));
    Ok(format!(
        "« {} »{about} ({}) : {}",
        written(&figure.item, zone),
        place.join(" › "),
        number(figure.value, figure.unit.as_deref())
    ))
}

fn describe(figure: &Figure) -> String {
    let place: Vec<&str> = [figure.block.as_deref(), figure.series.as_deref()]
        .into_iter()
        .flatten()
        .collect();
    format!(
        "{}{} = {} {}",
        place
            .iter()
            .map(|place| format!("{place} › "))
            .collect::<String>(),
        figure.item,
        figure.value,
        figure.unit.as_deref().unwrap_or_default()
    )
}

#[cfg(test)]
mod tests {
    use assistant_core::time::zone::{DEFAULT_ZONE, named_zone};
    use serde_json::json;

    use super::*;

    // Given an instant late in the evening at UTC and an owner in Tokyo
    // When a card names it
    // Then it is written as his day and hour, those his page shows
    #[test]
    fn a_figure_of_a_card_is_dated_in_the_owners_zone() {
        let tokyo = named_zone("Asia/Tokyo").unwrap().1;
        let said = written("2026-03-02T23:30:00Z", tokyo);
        assert!(said.contains("3 mars") && said.contains("08:30"), "{said}");
    }

    fn shows() -> Vec<Shown> {
        let display = json!({"title": "Budget", "summary": "Le 12 novembre : 42 achats.", "blocks": [
            {"type": "list", "label": "Le mois", "items": [
                {"title": "Solde", "text": "au 30 novembre", "value": -42.5, "unit": "€"}, {"title": "Dépenses", "value": 1204.5, "unit": "€"}]},
            {"type": "table", "label": "Par mois", "columns": [{"label": ""}, {"label": "Dépenses", "unit": "€"}, {"label": "Achats"}],
             "rows": [["2026-11", 1204.5, 42], ["2026-10", 900, 31]]},
            {"type": "list", "label": "Le mois d’avant", "items": [{"title": "Dépenses", "value": 900, "unit": "€"}]}
        ]});
        vec![Shown {
            label: "Votre page".into(),
            view: "page".into(),
            from: "real".into(),
            display: serde_json::from_value(display).unwrap(),
        }]
    }

    // Given a page with a negative balance, the same title in two lists and a table by month
    // When a figure is named with its view, its line, its unit and its value
    // Then it is found only when all four are exact, sign included, and Bosco writes its sentence;
    //   a number of the text, the other sign, another unit or an ambiguous title is refused with
    //   what the page shows
    #[test]
    fn a_figure_is_vouched_for_only_where_it_is() {
        let said = |value: Value| {
            let zone = named_zone(DEFAULT_ZONE).unwrap().1;
            sentence(&shows(), &value, zone).map(|s| s.replace(['\u{a0}', '\u{202f}'], " "))
        };
        assert_eq!(
            said(json!({"view": "page", "item": "Solde", "value": -42.5, "unit": "€"})).unwrap(),
            "« Solde », au 30 novembre (Budget › Le mois) : -42,50 €"
        );
        assert_eq!(
            said(json!({"view": "page", "item": "novembre 2026", "series": "Dépenses", "value": 1204.5, "unit": "€"})).unwrap(),
            "« novembre 2026 » (Budget › Par mois › Dépenses) : 1 204,50 €"
        );
        for (value, part) in [
            (
                json!({"view": "page", "item": "Solde", "value": 42.5, "unit": "€"}),
                "-42.5",
            ),
            (
                json!({"view": "page", "item": "Solde", "value": -42.5, "unit": "$"}),
                "-42.5",
            ),
            (
                json!({"view": "page", "item": "Solde", "value": -42.5}),
                "without a unit",
            ),
            (
                json!({"view": "page", "item": "Solde", "value": -42.51, "unit": "€"}),
                "-42.5",
            ),
            (
                json!({"view": "page", "item": "achats", "value": 42}),
                "no line",
            ),
            (
                json!({"view": "today", "item": "Solde", "value": -42.5, "unit": "€"}),
                "no view",
            ),
            (
                json!({"view": "page", "item": "Dépenses", "value": 900, "unit": "€"}),
                "several",
            ),
            (json!("Dépenses : 1204,50 €"), "known_total is"),
        ] {
            let why = said(value.clone()).unwrap_err();
            assert!(why.contains(part), "{value}: {why}");
        }
        assert!(checkable(&shows()));
    }
}
