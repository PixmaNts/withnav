//! What a drawing may hold. The page shows it as an image, where a browser already runs no script
//! and loads nothing; this list is the second lock. It keeps a drawing readable (only the theme's
//! colours, so that the four palettes and both modes work, and no text too small, too pale or out
//! of the picture) and light: what a small file could repeat without end is bounded, since a phone
//! would freeze on it.

use super::limits::SVG_BYTES;
use roxmltree::{Document, Node, NodeType, ParsingOptions};
use std::collections::BTreeSet;

const SVG: &str = "http://www.w3.org/2000/svg";

#[rustfmt::skip]
const ELEMENTS: [&str; 20] = [
    "svg", "g", "defs", "title", "desc", "rect", "circle", "ellipse", "line", "polyline",
    "polygon", "path", "text", "tspan", "pattern", "marker", "clipPath", "linearGradient",
    "radialGradient", "stop",
];

/// Attributes whose value is one or several numbers, or percentages.
#[rustfmt::skip]
const NUMBERS: [&str; 39] = [
    "x", "y", "x1", "y1", "x2", "y2", "cx", "cy", "r", "rx", "ry", "fx", "fy", "dx", "dy",
    "points", "width", "height", "offset", "viewBox", "rotate", "font-size", "letter-spacing",
    "stroke-width", "stroke-dasharray", "stroke-dashoffset", "stroke-miterlimit",
    "stroke-opacity", "fill-opacity", "opacity", "stop-opacity", "markerWidth", "markerHeight",
    "refX", "refY", "version", "font-weight", "orient", "d",
];
/// Attributes whose value is a word.
#[rustfmt::skip]
const WORDS: [&str; 17] = [
    "font-style", "text-anchor", "text-decoration", "dominant-baseline", "alignment-baseline",
    "stroke-linecap", "stroke-linejoin", "fill-rule", "clip-rule", "vector-effect",
    "patternUnits", "markerUnits", "gradientUnits", "clipPathUnits", "font-weight", "orient",
    "stroke-dasharray",
];
const TRANSFORMS: [&str; 3] = ["transform", "patternTransform", "gradientTransform"];
const COLOURS: [&str; 3] = ["fill", "stroke", "stop-color"];
const REFERENCES: [&str; 3] = ["clip-path", "marker-start", "marker-end"];
/// Shapes drawn many times over. One inside another would multiply: a few hundred bytes could
/// keep a browser busy for minutes.
const REPEATED: [&str; 3] = ["pattern", "marker", "clipPath"];

/// The colours of the theme, by the names the page writes into the drawing's root.
#[rustfmt::skip]
pub(super) const COLOUR_NAMES: [&str; 15] = [
    "foreground", "muted-foreground", "background", "card", "muted", "border", "chart-1",
    "chart-2", "chart-3", "chart-4", "chart-5", "ok", "warn", "bad", "info",
];

/// The width of a phone, which every drawing is brought to.
const PHONE: f64 = 360.0;
/// The smallest text, in units, once the drawing is brought to the width of a phone.
pub(super) const SMALLEST_TEXT: f64 = 10.0;
/// The most a drawing may be higher than wide.
const TALLEST: f64 = 4.0;
const MOST_NODES: u32 = 4000;
const MOST_ELEMENTS: usize = 1500;
/// The most pairs of numbers in all paths and point lists together.
const MOST_POINTS: usize = 5000;
/// The most elements in one pattern, marker or clipPath.
const MOST_REPEATED: usize = 20;
const DEEPEST: usize = 32;
/// The largest number either way, sizes and coordinates alike.
const FAR: f64 = 10_000.0;
/// How much transforms may shrink or enlarge what they hold, all together.
const SCALES: std::ops::RangeInclusive<f64> = 0.05..=20.0;
/// The steepest skew, in degrees; near 90 a shape has no end.
const STEEPEST: f64 = 60.0;
/// The least opacity a text may have.
const FAINTEST: f64 = 0.4;

/// Why `svg` is refused, each problem once; nothing when it can be shown.
pub(super) fn problems(svg: &str) -> Vec<String> {
    if svg.len() > SVG_BYTES {
        return vec![format!("is {} bytes long; at most {SVG_BYTES}", svg.len())];
    }
    let options = ParsingOptions {
        nodes_limit: MOST_NODES,
        ..ParsingOptions::default()
    };
    let document = match Document::parse_with_options(svg, options) {
        Ok(document) => document,
        Err(roxmltree::Error::NodesLimitReached) => {
            return vec![format!("holds more than {MOST_ELEMENTS} elements")];
        }
        Err(error) => return vec![format!("is not well-formed XML: {error}")],
    };
    let root = document.root_element();
    if root.tag_name().name() != "svg" || root.tag_name().namespace() != Some(SVG) {
        return vec![format!("must be one <svg xmlns=\"{SVG}\"> element")];
    }
    let mut found = BTreeSet::new();
    let view = view_box(root).unwrap_or_else(|| {
        found.insert(format!(
            "<svg> needs viewBox=\"0 0 360 <height>\", four numbers, at most {TALLEST} times higher than wide"
        ));
        [0.0, 0.0, PHONE, PHONE]
    });
    if document
        .descendants()
        .any(|node| node.node_type() == NodeType::PI)
    {
        found.insert("an XML instruction (<?…?>) is not allowed".into());
    }
    let elements = document.descendants().filter(Node::is_element).count();
    if elements > MOST_ELEMENTS {
        found.insert(format!(
            "holds {elements} elements; at most {MOST_ELEMENTS}"
        ));
    }
    let mut reader = Reader {
        view,
        points: 0,
        found,
    };
    reader.element(root, &Place::start(), 0);
    if reader.points / 2 > MOST_POINTS {
        reader.found.insert(format!(
            "holds {} points in its paths and lines; at most {MOST_POINTS}",
            reader.points / 2
        ));
    }
    reader.found.into_iter().collect()
}

/// The drawing's own units: its left, top, width and height.
fn view_box(root: Node) -> Option<[f64; 4]> {
    let numbers: Vec<f64> = root
        .attribute("viewBox")?
        .split([' ', ','])
        .filter(|part| !part.is_empty())
        .map(|part| part.parse().ok().filter(|n: &f64| n.abs() <= FAR))
        .collect::<Option<_>>()?;
    let [left, top, width, height] = numbers[..] else {
        return None;
    };
    (width >= 1.0 && height >= 1.0 && height <= TALLEST * width)
        .then_some([left, top, width, height])
}

/// `[a, b, c, d, e, f]` as SVG writes a matrix.
type Matrix = [f64; 6];

fn product(m: Matrix, n: Matrix) -> Matrix {
    [
        m[0] * n[0] + m[2] * n[1],
        m[1] * n[0] + m[3] * n[1],
        m[0] * n[2] + m[2] * n[3],
        m[1] * n[2] + m[3] * n[3],
        m[0] * n[4] + m[2] * n[5] + m[4],
        m[1] * n[4] + m[3] * n[5] + m[5],
    ]
}

/// What an element takes from those that hold it.
#[derive(Clone)]
struct Place {
    matrix: Matrix,
    font: f64,
    opacity: f64,
    filled: bool,
    clipped: bool,
    repeated: bool,
    /// Where text would be written next.
    at: (f64, f64),
}

impl Place {
    fn start() -> Self {
        Self {
            matrix: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            // What a browser takes when nothing says it.
            font: 16.0,
            opacity: 1.0,
            filled: true,
            clipped: false,
            repeated: false,
            at: (0.0, 0.0),
        }
    }

    /// The least and the most the transforms stretch in any direction, near enough.
    fn stretch(&self) -> (f64, f64) {
        let [a, b, c, d, ..] = self.matrix;
        let most = a.hypot(b).max(c.hypot(d));
        let area = (a * d - b * c).abs();
        (if most > 0.0 { area / most } else { 0.0 }, most)
    }
}

struct Reader {
    view: [f64; 4],
    points: usize,
    found: BTreeSet<String>,
}

impl Reader {
    /// A length of a drawing 360 units wide, in this drawing's units.
    fn units(&self, length: f64) -> f64 {
        length * self.view[2] / PHONE
    }

    fn element(&mut self, node: Node, above: &Place, depth: usize) {
        let name = node.tag_name().name();
        if node.tag_name().namespace() != Some(SVG) || !ELEMENTS.contains(&name) {
            self.found.insert(format!(
                "<{name}> is not allowed; the elements are {}",
                ELEMENTS.join(", ")
            ));
            return;
        }
        if name == "svg" && depth > 0 {
            self.found
                .insert("<svg> must not stand inside another".into());
            return;
        }
        if depth > DEEPEST {
            self.found
                .insert(format!("nests more than {DEEPEST} elements"));
            return;
        }
        let mut place = above.clone();
        place.repeated |= REPEATED.contains(&name);
        // Where a text starts comes before what moves it, whatever order they are written in.
        let mut attributes: Vec<_> = node.attributes().collect();
        attributes.sort_by_key(|attribute| !["x", "y"].contains(&attribute.name()));
        for attribute in attributes {
            let key = attribute.name();
            let refused = if attribute.namespace().is_some() {
                Some("is not allowed: a drawing refers to nothing outside".to_owned())
            } else {
                self.attribute(name, key, attribute.value(), &mut place)
            };
            if let Some(why) = refused {
                self.found.insert(format!("<{name}> {key} {why}"));
            }
        }
        let (least, most) = place.stretch();
        if !SCALES.contains(&least) || !SCALES.contains(&most) {
            self.found.insert(format!(
                "<{name}> transform must keep the scale between {} and {}, those above it included",
                SCALES.start(),
                SCALES.end()
            ));
        }
        if REPEATED.contains(&name) {
            self.repeated(node, name);
        }
        if ["text", "tspan"].contains(&name) {
            self.text(node, name, &place);
        }
        for child in node.children().filter(Node::is_element) {
            self.element(child, &place, depth + 1);
        }
    }

    /// Why this attribute is refused; what its value changes for the elements inside goes in `place`.
    fn attribute(
        &mut self,
        name: &str,
        key: &str,
        value: &str,
        place: &mut Place,
    ) -> Option<String> {
        if COLOURS.contains(&key) {
            if key == "fill" {
                place.filled = !["none", "transparent"].contains(&value);
            }
            return colour(value, place.repeated);
        }
        if REFERENCES.contains(&key) {
            place.clipped |= key == "clip-path" && value != "none";
            return reference(value, place.repeated);
        }
        if TRANSFORMS.contains(&key) {
            return match transform(value, key == "patternTransform") {
                Ok(matrix) => {
                    if key == "transform" {
                        place.matrix = product(place.matrix, matrix);
                    }
                    None
                }
                Err(why) => Some(why),
            };
        }
        if key == "id" {
            return (!identifier(value)).then(|| "must be letters, digits, - and _".to_owned());
        }
        if key == "font-family" {
            return Some("is not allowed: Bosco sets the font".to_owned());
        }
        let word = value.bytes().all(|b| b.is_ascii_alphabetic() || b == b'-');
        if WORDS.contains(&key) && word && !value.is_empty() {
            return None;
        }
        if !NUMBERS.contains(&key) {
            return Some(format!(
                "is not allowed; style a shape with its own attributes ({}, font-size, stroke-width…)",
                COLOURS.join(", ")
            ));
        }
        let Some(numbers) = numbers(value, key == "d") else {
            return Some("must be numbers, without a unit".to_owned());
        };
        if numbers.iter().any(|(n, _)| n.abs() > FAR) {
            return Some(format!("must stay between -{FAR} and {FAR}"));
        }
        let first = numbers.first().copied();
        let percent = numbers.iter().any(|(_, percent)| *percent);
        match key {
            "d" | "points" => self.points += numbers.len(),
            "font-size" => {
                if percent {
                    return Some("must be numbers, without a unit".to_owned());
                }
                place.font = first?.0;
            }
            "opacity" | "fill-opacity" => {
                let (value, percent) = first?;
                let value = if percent { value / 100.0 } else { value };
                place.opacity *= value.clamp(0.0, 1.0);
            }
            "letter-spacing" => {
                return numbers
                    .iter()
                    .any(|(n, _)| !(-1.0..=20.0).contains(n))
                    .then(|| "must be between -1 and 20".to_owned());
            }
            "stroke-dasharray" => {
                let whole: f64 = numbers.iter().map(|(n, _)| n).sum();
                let least = self.units(1.0);
                let short = percent || whole < least || numbers.iter().any(|(n, _)| *n < 0.0);
                return short.then(|| format!("must add up to {least} or more"));
            }
            "x" | "y" | "dx" | "dy" if ["text", "tspan"].contains(&name) => {
                let (value, percent) = first?;
                let along = if key.ends_with('x') { 0 } else { 1 };
                let value = if percent {
                    self.view[along] * f64::from(key.len() == 1)
                        + value / 100.0 * self.view[along + 2]
                } else {
                    value
                };
                let at = if along == 0 {
                    &mut place.at.0
                } else {
                    &mut place.at.1
                };
                *at = if key.len() == 1 { value } else { *at + value };
            }
            _ => {}
        }
        None
    }

    /// A pattern is painted once per tile and a marker once per line: neither may be tiny or long.
    fn repeated(&mut self, node: Node, name: &str) {
        let inside = node.descendants().filter(Node::is_element).count() - 1;
        if inside > MOST_REPEATED {
            self.found.insert(format!(
                "<{name}> holds {inside} elements; at most {MOST_REPEATED}"
            ));
        }
        if name == "pattern" {
            let least = self.units(2.0);
            let side = |key: &str| {
                node.attribute(key)
                    .and_then(|value| value.parse::<f64>().ok())
                    .is_some_and(|value| value >= least)
            };
            if node.attribute("patternUnits") != Some("userSpaceOnUse")
                || !side("width")
                || !side("height")
            {
                self.found.insert(format!(
                    "<pattern> needs patternUnits=\"userSpaceOnUse\", and a width and a height of {least} or more"
                ));
            }
        }
    }

    /// Whether the words this element holds itself can be read on a phone.
    fn text(&mut self, node: Node, name: &str, place: &Place) {
        let written = node.children().any(|child| {
            child.is_text() && child.text().is_some_and(|text| !text.trim().is_empty())
        });
        if !written {
            return;
        }
        if place.repeated {
            self.found.insert(format!(
                "<{name}> must not stand inside a pattern, a marker or a clipPath"
            ));
            return;
        }
        let size = place.font * place.stretch().0;
        if size / self.view[2] * PHONE < SMALLEST_TEXT - 1e-6 {
            self.found.insert(format!(
                "<{name}> is too small on a phone: its font-size, transforms included, must be {:.0} or more with this viewBox",
                self.units(SMALLEST_TEXT).ceil()
            ));
        }
        let [left, top, width, height] = self.view;
        let [a, b, c, d, e, f] = place.matrix;
        let (x, y) = place.at;
        let (x, y) = (a * x + c * y + e, b * x + d * y + f);
        if !(left - size..=left + width + size).contains(&x)
            || !(top - size..=top + height + size).contains(&y)
        {
            self.found
                .insert(format!("<{name}> starts outside the viewBox"));
        }
        if !place.filled || place.opacity < FAINTEST {
            self.found.insert(format!(
                "<{name}> cannot be seen: it needs a fill and an opacity of {FAINTEST} or more"
            ));
        }
        if place.clipped {
            self.found.insert(format!(
                "<{name}> must not stand under a clip-path, which could hide it"
            ));
        }
    }
}

/// The numbers of `value`, each with whether it is a percentage. A path's letters stand between
/// them; anywhere else a letter is a unit, whose size depends on the reader's screen. `px` is the
/// drawing's own unit.
fn numbers(value: &str, path: bool) -> Option<Vec<(f64, bool)>> {
    let bytes = value.as_bytes();
    let digits = |from: usize| {
        bytes[from..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count()
    };
    let mut found = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let b = bytes[at];
        if b.is_ascii_whitespace() || b == b',' || (path && b"MmLlHhVvCcSsQqTtAaZz".contains(&b)) {
            at += 1;
            continue;
        }
        let start = at;
        at += usize::from(b == b'-' || b == b'+');
        let whole = digits(at);
        at += whole;
        let mut part = 0;
        if bytes.get(at) == Some(&b'.') {
            part = digits(at + 1);
            at += 1 + part;
        }
        if whole + part == 0 {
            return None;
        }
        if matches!(bytes.get(at), Some(b'e' | b'E')) {
            let sign = usize::from(matches!(bytes.get(at + 1), Some(b'-' | b'+')));
            let power = digits(at + 1 + sign);
            if power > 0 {
                at += 1 + sign + power;
            }
        }
        let number: f64 = value.get(start..at)?.parse().ok()?;
        let percent = !path && bytes.get(at) == Some(&b'%');
        if percent {
            at += 1;
        } else if !path && value.get(at..at + 2) == Some("px") {
            at += 2;
        }
        let parted = bytes
            .get(at)
            .is_none_or(|b| path || b.is_ascii_whitespace() || b",-+.".contains(b));
        if !parted {
            return None;
        }
        found.push((number, percent));
    }
    (!found.is_empty() || path).then_some(found)
}

/// The matrix of a list of transforms. A pattern may only be moved and turned: a smaller one would
/// be painted many more times.
fn transform(value: &str, moved_only: bool) -> Result<Matrix, String> {
    const FORM: &str =
        "must be translate, scale, rotate, skewX, skewY or matrix, with their numbers";
    let mut matrix = Place::start().matrix;
    let mut rest = value.trim_start_matches([' ', ',', '\n', '\t']);
    while !rest.is_empty() {
        let (name, tail) = rest.split_once('(').ok_or(FORM)?;
        let (inside, tail) = tail.split_once(')').ok_or(FORM)?;
        let numbers = numbers(inside, false).ok_or(FORM)?;
        if numbers.iter().any(|(_, percent)| *percent) {
            return Err(FORM.to_owned());
        }
        let n: Vec<f64> = numbers.into_iter().map(|(n, _)| n).collect();
        if n.iter().any(|n| n.abs() > FAR) {
            return Err(format!("must stay between -{FAR} and {FAR}"));
        }
        let name = name.trim();
        if moved_only && !["translate", "rotate"].contains(&name) {
            return Err("may only move or turn: translate, rotate".to_owned());
        }
        let step = match (name, n.as_slice()) {
            ("translate", [x]) => [1.0, 0.0, 0.0, 1.0, *x, 0.0],
            ("translate", [x, y]) => [1.0, 0.0, 0.0, 1.0, *x, *y],
            ("scale", [s]) => [*s, 0.0, 0.0, *s, 0.0, 0.0],
            ("scale", [x, y]) => [*x, 0.0, 0.0, *y, 0.0, 0.0],
            ("rotate", [angle]) => turn(*angle),
            ("rotate", [angle, x, y]) => product(
                product([1.0, 0.0, 0.0, 1.0, *x, *y], turn(*angle)),
                [1.0, 0.0, 0.0, 1.0, -x, -y],
            ),
            ("skewX" | "skewY", [angle]) => {
                if angle.abs() > STEEPEST {
                    return Err(format!("must not skew by more than {STEEPEST} degrees"));
                }
                let lean = angle.to_radians().tan();
                if name == "skewX" {
                    [1.0, 0.0, lean, 1.0, 0.0, 0.0]
                } else {
                    [1.0, lean, 0.0, 1.0, 0.0, 0.0]
                }
            }
            ("matrix", [a, b, c, d, e, f]) => [*a, *b, *c, *d, *e, *f],
            _ => return Err(FORM.to_owned()),
        };
        matrix = product(matrix, step);
        rest = tail.trim_start_matches([' ', ',', '\n', '\t']);
    }
    Ok(matrix)
}

fn turn(degrees: f64) -> Matrix {
    let (sin, cos) = degrees.to_radians().sin_cos();
    [cos, sin, -sin, cos, 0.0, 0.0]
}

fn identifier(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 64
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Whether `value` is `url(#id)`, a reference to a part of the same drawing.
fn inner(value: &str) -> bool {
    value
        .strip_prefix("url(#")
        .and_then(|rest| rest.strip_suffix(')'))
        .is_some_and(identifier)
}

const NESTED: &str = "must not refer to another shape inside a pattern, a marker or a clipPath";

fn colour(value: &str, repeated: bool) -> Option<String> {
    if inner(value) {
        return repeated.then(|| NESTED.to_owned());
    }
    let known = ["none", "currentColor", "transparent"].contains(&value)
        || value
            .strip_prefix("var(--")
            .and_then(|rest| rest.strip_suffix(')'))
            .is_some_and(|name| COLOUR_NAMES.contains(&name));
    (!known).then(|| {
        format!(
            "must be a colour of the theme: none, currentColor or var(--…) with {}",
            COLOUR_NAMES.join(", ")
        )
    })
}

fn reference(value: &str, repeated: bool) -> Option<String> {
    if value == "none" {
        return None;
    }
    if !inner(value) {
        return Some("must be url(#id) of this drawing".to_owned());
    }
    repeated.then(|| NESTED.to_owned())
}
