use std::f64::consts::TAU;

use heritage_dos_console::{Attr, COLS, Color, ROWS, ScreenBuffer};

use super::TEXT;
use crate::formula::CalcValue;
use crate::sheet::{Address, CellRange, Sheet};

const AXIS: Attr = Attr::new(Color::LightGray, Color::Black);
const TITLE: Attr = Attr::new(Color::White, Color::Black);
const SERIES: [(char, Color); 6] = [
    ('█', Color::LightCyan),
    ('▓', Color::Yellow),
    ('▒', Color::LightGreen),
    ('░', Color::LightMagenta),
    ('■', Color::LightRed),
    ('+', Color::White),
];
const LEFT: usize = 12;
const RIGHT: usize = COLS - 4;
const TOP: usize = 4;
const BOTTOM: usize = 17;
const WIDTH: usize = RIGHT - LEFT + 1;
const HEIGHT: usize = BOTTOM - TOP + 1;

#[derive(Clone, Copy, Default)]
pub(super) enum GraphType {
    #[default]
    Line,
    Bar,
    Xy,
    StackedBar,
    Pie,
}

impl GraphType {
    fn name(self) -> &'static str {
        match self {
            Self::Line => "Line",
            Self::Bar => "Bar",
            Self::Xy => "XY",
            Self::StackedBar => "Stacked-Bar",
            Self::Pie => "Pie",
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum GraphTitle {
    First,
    Second,
    X,
    Y,
}

#[derive(Default)]
pub(super) struct GraphSettings {
    pub(super) kind: GraphType,
    pub(super) ranges: [Option<CellRange>; 7],
    pub(super) titles: [String; 4],
}

impl GraphSettings {
    pub(super) fn draw(&self, sheet: &Sheet, screen: &mut ScreenBuffer) {
        let border = "═".repeat(COLS - 2);
        screen.write_str(0, 0, &format!("╔{border}╗"), AXIS);
        screen.write_str(ROWS - 1, 0, &format!("╚{border}╝"), AXIS);
        for row in 1..ROWS - 1 {
            screen.write_str(row, 0, "║", AXIS);
            screen.write_str(row, COLS - 1, "║", AXIS);
        }
        screen.write_str(0, 2, &format!(" {} ", self.kind.name()), TITLE);
        centered(
            screen,
            1,
            1,
            COLS - 2,
            &self.titles[GraphTitle::First as usize],
            TITLE,
        );
        centered(
            screen,
            2,
            1,
            COLS - 2,
            &self.titles[GraphTitle::Second as usize],
            TEXT,
        );
        centered(
            screen,
            ROWS - 2,
            1,
            COLS - 2,
            "Press any key to return",
            TEXT,
        );

        let read = |range: Option<CellRange>| {
            range
                .into_iter()
                .flat_map(CellRange::addresses)
                .collect::<Vec<_>>()
        };
        let [x, ranges @ ..] = self.ranges;
        let x = read(x);
        let series: Vec<_> = ranges
            .iter()
            .enumerate()
            .filter_map(|(index, &range)| {
                range.map(|range| Series {
                    index,
                    values: range
                        .addresses()
                        .map(|address| number(sheet, address))
                        .collect(),
                })
            })
            .collect();
        let label = |index: usize| {
            x.get(index)
                .and_then(|&address| cell_value(sheet, address))
                .map_or_else(
                    || (index + 1).to_string(),
                    |value| match value {
                        CalcValue::Text(text) => text,
                        CalcValue::Number(n) if n.is_finite() => axis_number(n),
                        _ => String::new(),
                    },
                )
        };
        let result = match self.kind {
            GraphType::Pie => draw_pie(screen, &series, label),
            GraphType::Xy => {
                let x: Vec<_> = x.iter().map(|&address| number(sheet, address)).collect();
                self.draw_axes(screen, &series, label, Some(&x))
            }
            _ => self.draw_axes(screen, &series, label, None),
        };
        if let Err(message) = result {
            centered(screen, ROWS / 2, 1, COLS - 2, message, TITLE);
        }
    }

    fn draw_axes(
        &self,
        screen: &mut ScreenBuffer,
        series: &[Series],
        label: impl Fn(usize) -> String,
        x: Option<&[Option<f64>]>,
    ) -> Result<(), &'static str> {
        let count = series.iter().map(|s| s.values.len()).max().unwrap_or(0);
        let x_values = x.unwrap_or_default();
        let mut positions = x_values.iter().take(count).flatten().copied();
        let x_scale = Scale::from_values(positions.clone());
        if x.is_some() && x_scale.is_none() {
            return Err("Set a numeric X range for an XY graph.");
        }
        let values = || {
            series
                .iter()
                .flat_map(|s| s.values.iter().enumerate())
                .filter(|(index, _)| {
                    x.is_none() || x_values.get(*index).is_some_and(Option::is_some)
                })
                .filter_map(|(_, value)| *value)
        };
        let Some(mut y_scale) = Scale::from_values(values()) else {
            return Err("Set a numeric data range in Graph A through F.");
        };

        let stacked = matches!(self.kind, GraphType::StackedBar);
        let bars = stacked || matches!(self.kind, GraphType::Bar);
        if bars {
            y_scale.min = y_scale.min.min(0.0);
            y_scale.max = y_scale.max.max(0.0);
        }
        if stacked {
            for index in 0..count {
                let mut totals = [0.0; 2];
                for value in series.iter().filter_map(|s| s.value(index)) {
                    totals[usize::from(value.is_sign_positive())] += value / y_scale.factor;
                }
                y_scale.min = y_scale.min.min(totals[0]);
                y_scale.max = y_scale.max.max(totals[1]);
            }
        }

        let y_title = &self.titles[GraphTitle::Y as usize];
        screen.write_str(TOP - 1, 2, &clip(y_title, COLS - 4), TITLE);
        draw_y_axis(screen, y_scale, bars);
        let label_row = BOTTOM + 2;
        if bars {
            let per_group = if stacked { 1 } else { series.len() };
            let shown = count.min(WIDTH / (per_group + 1));
            let categories: Vec<_> = (0..shown).map(|i| sample(i, shown, count)).collect();
            draw_bars(screen, y_scale, series, &categories, stacked);
            draw_category_labels(screen, label_row, &categories, label, |i| {
                let (start, end) = group(i, shown);
                (start + end - 1) / 2
            });
            if shown < count {
                let message = format!("Showing {shown} of {count} categories");
                centered(screen, ROWS - 3, 1, COLS - 2, &message, TEXT);
            }
        } else if let Some(scale) = x_scale {
            draw_lines(screen, y_scale, series, |i| {
                x_values
                    .get(i)
                    .copied()
                    .flatten()
                    .map(|value| LEFT + scale.offset(value / scale.factor, WIDTH - 1))
            });
            let (low, high) = positions.next().map_or((0.0, 0.0), |first| {
                positions.fold((first, first), |(low, high), value| {
                    (low.min(value), high.max(value))
                })
            });
            if low == high {
                centered(screen, label_row, LEFT, WIDTH, &axis_number(low), TEXT);
            } else {
                screen.write_str(label_row, LEFT, &axis_number(low), TEXT);
                let high = axis_number(high);
                screen.write_str(label_row, RIGHT + 1 - high.len(), &high, TEXT);
            }
        } else {
            let column = |i| LEFT + sample(i, count, WIDTH);
            draw_lines(screen, y_scale, series, |i| Some(column(i)));
            let categories: Vec<_> = (0..count).collect();
            draw_category_labels(screen, label_row, &categories, label, column);
        }
        centered(
            screen,
            BOTTOM + 3,
            LEFT,
            WIDTH,
            &self.titles[GraphTitle::X as usize],
            TITLE,
        );
        draw_legend(screen, series);
        Ok(())
    }
}

struct Series {
    index: usize,
    values: Vec<Option<f64>>,
}

impl Series {
    fn value(&self, index: usize) -> Option<f64> {
        self.values.get(index).copied().flatten()
    }
}

#[derive(Clone, Copy)]
struct Scale {
    factor: f64,
    min: f64,
    max: f64,
}

impl Scale {
    fn from_values(mut values: impl Iterator<Item = f64>) -> Option<Self> {
        let first = values.next()?;
        let (min, max) = values.fold((first, first), |(min, max), n| (min.min(n), max.max(n)));
        let factor = min.abs().max(max.abs());
        let factor = if factor == 0.0 { 1.0 } else { factor };
        Some(Self {
            factor,
            min: min / factor,
            max: max / factor,
        })
    }

    fn offset(self, normalized: f64, steps: usize) -> usize {
        if self.min == self.max {
            return steps / 2;
        }
        (((normalized - self.min) / (self.max - self.min)) * steps as f64)
            .round()
            .clamp(0.0, steps as f64) as usize
    }
}

fn cell_value(sheet: &Sheet, address: Address) -> Option<CalcValue> {
    Some(sheet.cell(address)?.content.as_ref()?.value())
}

fn number(sheet: &Sheet, address: Address) -> Option<f64> {
    match cell_value(sheet, address) {
        Some(CalcValue::Number(value)) if value.is_finite() => Some(value),
        _ => None,
    }
}

fn group(index: usize, count: usize) -> (usize, usize) {
    (
        LEFT + index * WIDTH / count,
        LEFT + (index + 1) * WIDTH / count,
    )
}

fn sample(index: usize, from: usize, to: usize) -> usize {
    if from <= 1 {
        (to - 1) / 2
    } else {
        (index * (to - 1) + (from - 1) / 2) / (from - 1)
    }
}

fn clip(text: &str, width: usize) -> String {
    text.chars().take(width).collect()
}

fn centered(
    screen: &mut ScreenBuffer,
    row: usize,
    col: usize,
    width: usize,
    text: &str,
    attr: Attr,
) {
    let text = clip(text, width);
    screen.write_str(row, col + (width - text.chars().count()) / 2, &text, attr);
}

fn axis_number(n: f64) -> String {
    if n == 0.0 {
        "0".to_owned()
    } else if !(0.01..100_000.0).contains(&n.abs()) {
        format!("{n:.1e}")
    } else {
        let text = format!("{n:.2}");
        text.trim_end_matches('0').trim_end_matches('.').to_owned()
    }
}

fn draw_y_axis(screen: &mut ScreenBuffer, scale: Scale, bars: bool) {
    for row in TOP..=BOTTOM {
        screen.write_str(row, LEFT - 1, "│", AXIS);
    }
    screen.write_str(
        BOTTOM + 1,
        LEFT - 1,
        &format!("└{}", "─".repeat(WIDTH)),
        AXIS,
    );
    let steps = if bars { HEIGHT } else { HEIGHT - 1 };
    if scale.min == scale.max {
        let row = if bars { BOTTOM } else { BOTTOM - steps / 2 };
        draw_tick(screen, row, scale.min * scale.factor);
        return;
    }
    for level in [0, steps / 2, steps] {
        let level_row = if bars {
            BOTTOM + 1 - level
        } else {
            BOTTOM - level
        };
        let proportion = level as f64 / steps as f64;
        let value = scale.min + (scale.max - scale.min) * proportion;
        draw_tick(screen, level_row, value * scale.factor);
    }
    if bars && scale.min < 0.0 && scale.max > 0.0 {
        let row = BOTTOM + 1 - scale.offset(0.0, HEIGHT);
        if row < BOTTOM + 1 {
            screen.write_str(row, LEFT, &"─".repeat(WIDTH), AXIS);
            draw_tick(screen, row, 0.0);
        }
    }
}

fn draw_tick(screen: &mut ScreenBuffer, row: usize, value: f64) {
    let width = LEFT - 3;
    let text = format!("{:>width$}", axis_number(value));
    screen.write_str(row, 1, &text, TEXT);
    screen.write_str(
        row,
        LEFT - 1,
        if row == BOTTOM + 1 { "└" } else { "┤" },
        AXIS,
    );
}

fn draw_legend(screen: &mut ScreenBuffer, series: &[Series]) {
    let start = (COLS - series.len() * 6) / 2;
    for (i, s) in series.iter().enumerate() {
        let (symbol, color) = SERIES[s.index];
        let letter = char::from(b'A' + s.index as u8);
        screen.write_str(
            BOTTOM + 4,
            start + i * 6,
            &format!("{symbol} {letter}"),
            Attr::new(color, Color::Black),
        );
    }
}

fn draw_category_labels(
    screen: &mut ScreenBuffer,
    row: usize,
    categories: &[usize],
    label: impl Fn(usize) -> String,
    column: impl Fn(usize) -> usize,
) {
    let mut next = LEFT;
    for (rank, &index) in categories.iter().enumerate() {
        let center = column(rank);
        if center < next {
            continue;
        }
        let text = clip(&label(index), 12);
        let width = text.chars().count();
        if width == 0 {
            continue;
        }
        let start = center
            .saturating_sub(width / 2)
            .clamp(LEFT, RIGHT + 1 - width);
        if start >= next {
            screen.write_str(row, start, &text, TEXT);
            next = start + width + 1;
        }
    }
}

fn draw_bars(
    screen: &mut ScreenBuffer,
    scale: Scale,
    series: &[Series],
    categories: &[usize],
    stacked: bool,
) {
    for (rank, &index) in categories.iter().enumerate() {
        let (start, end) = group(rank, categories.len());
        let columns = if stacked { 1 } else { series.len() };
        let width = ((end - start - 1) / columns).clamp(1, 8);
        let start = start + (end - start - columns * width) / 2;
        let mut totals = [0.0; 2];
        for (slot, s) in series.iter().enumerate() {
            let Some(value) = s.value(index) else {
                continue;
            };
            if value == 0.0 {
                continue;
            }
            let value = value / scale.factor;
            let total = &mut totals[usize::from(value.is_sign_positive())];
            let base = if stacked { *total } else { 0.0 };
            *total += value;
            let low = scale.offset(base.min(base + value), HEIGHT);
            let high = scale.offset(base.max(base + value), HEIGHT);
            let (symbol, color) = SERIES[s.index];
            let fill = symbol.to_string().repeat(width);
            let col = if stacked { start } else { start + slot * width };
            for level in low + 1..=high {
                screen.write_str(
                    BOTTOM + 1 - level,
                    col,
                    &fill,
                    Attr::new(color, Color::Black),
                );
            }
        }
    }
}

fn draw_lines(
    screen: &mut ScreenBuffer,
    scale: Scale,
    series: &[Series],
    column: impl Fn(usize) -> Option<usize>,
) {
    for s in series {
        let (symbol, color) = SERIES[s.index];
        let attr = Attr::new(color, Color::Black);
        let mut previous = None;
        for (index, &value) in s.values.iter().enumerate() {
            let point = column(index)
                .zip(value)
                .map(|(col, value)| (col, BOTTOM - scale.offset(value / scale.factor, HEIGHT - 1)));
            if let Some(end) = point {
                draw_line(screen, previous.unwrap_or(end), end, symbol, attr);
            }
            previous = point;
        }
    }
}

fn draw_line(
    screen: &mut ScreenBuffer,
    start: (usize, usize),
    end: (usize, usize),
    symbol: char,
    attr: Attr,
) {
    let steps = start.0.abs_diff(end.0).max(start.1.abs_diff(end.1)).max(1);
    let mut buffer = [0; 4];
    let text = symbol.encode_utf8(&mut buffer);
    for i in 0..=steps {
        let position = |a, b| (a * (steps - i) + b * i + steps / 2) / steps;
        screen.write_str(
            position(start.1, end.1),
            position(start.0, end.0),
            text,
            attr,
        );
    }
}

fn draw_pie(
    screen: &mut ScreenBuffer,
    series: &[Series],
    label: impl Fn(usize) -> String,
) -> Result<(), &'static str> {
    let positive = || {
        series
            .iter()
            .find(|s| s.index == 0)
            .into_iter()
            .flat_map(|s| {
                s.values
                    .iter()
                    .enumerate()
                    .filter_map(|(i, value)| value.filter(|&n| n > 0.0).map(|n| (i, n)))
            })
    };
    let largest = positive().map(|(_, n)| n).fold(0.0, f64::max);
    if largest == 0.0 {
        return Err("Set a data range with positive values in Graph A.");
    }
    let total: f64 = positive().map(|(_, n)| n / largest).sum();
    let mut end = 0.0;
    let slices: Vec<_> = positive()
        .map(|(index, value)| {
            let fraction = (value / largest) / total;
            end += fraction;
            (index, fraction, end)
        })
        .collect();
    for row in 4..=20 {
        let y = (12.0 - row as f64) / 8.0;
        for col in 3..=43 {
            let x = (col as f64 - 23.0) / 20.0;
            if x * x + y * y <= 1.0 {
                let fraction = x.atan2(y).rem_euclid(TAU) / TAU;
                let slice = slices
                    .partition_point(|&(_, _, end)| end <= fraction)
                    .min(slices.len() - 1);
                let (symbol, color) = SERIES[slice % SERIES.len()];
                let mut buffer = [0; 4];
                screen.write_str(
                    row,
                    col,
                    symbol.encode_utf8(&mut buffer),
                    Attr::new(color, Color::Black),
                );
            }
        }
    }
    const LEGEND_ROWS: usize = 16;
    let shown = if slices.len() > LEGEND_ROWS {
        LEGEND_ROWS - 1
    } else {
        slices.len()
    };
    for (i, &(index, fraction, _)) in slices.iter().take(shown).enumerate() {
        let (symbol, color) = SERIES[i % SERIES.len()];
        let label = clip(&label(index), 21);
        let text = format!("{symbol} {label}  {:.1}%", fraction * 100.0);
        screen.write_str(TOP + i, 46, &text, Attr::new(color, Color::Black));
    }
    if shown < slices.len() {
        screen.write_str(
            TOP + shown,
            46,
            &format!("{} more slices", slices.len() - shown),
            TEXT,
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use heritage_dos_console::CodePage;

    use super::*;

    fn preview(kind: GraphType, ranges: &[&str], entries: &[(&str, &str)]) -> Vec<String> {
        let mut sheet = Sheet::default();
        for &(cell, value) in entries {
            sheet.enter(Address::parse(cell).unwrap(), value).unwrap();
        }
        let mut graph = GraphSettings {
            kind,
            ..GraphSettings::default()
        };
        for (slot, range) in graph.ranges.iter_mut().zip(ranges) {
            *slot = CellRange::parse(range);
        }
        let mut screen = ScreenBuffer::new(CodePage::Cp437);
        graph.draw(&sheet, &mut screen);
        screen.render_text_lines()
    }

    #[test]
    fn stage_5i_xy_uses_numeric_x_distances_and_leaves_gaps() {
        let lines = preview(
            GraphType::Xy,
            &["A1..A4", "B1..B4"],
            &[
                ("A1", "0"),
                ("A2", "10"),
                ("A3", "not numeric"),
                ("A4", "100"),
                ("B1", "0"),
                ("B2", "100"),
                ("B3", "999"),
                ("B4", "0"),
            ],
        );
        assert_eq!(lines[TOP].chars().position(|ch| ch == '█'), Some(LEFT + 6));
        assert_eq!(lines[BOTTOM].chars().nth(RIGHT), Some('█'));
        assert!(lines[TOP..BOTTOM].iter().all(|line| {
            line.chars()
                .skip(LEFT + 7)
                .take(WIDTH - 8)
                .all(|ch| ch != '█')
        }));
        assert!(lines[BOTTOM + 2].contains("100"));
        assert!(!lines[TOP].contains("999"));
    }

    #[test]
    fn stage_5i_stacked_bars_accumulate_positive_and_negative_values_separately() {
        let lines = preview(
            GraphType::StackedBar,
            &["", "A1..A2", "B1..B2"],
            &[("A1", "2"), ("B1", "3"), ("A2", "-4"), ("B2", "-1")],
        );
        assert!(lines[TOP].contains('▓'));
        assert!(lines[TOP].contains('5'));
        assert!(lines[TOP + 5].contains('█'));
        assert!(lines[BOTTOM - 2].contains('█'));
        assert!(lines[BOTTOM].contains('▓'));
        assert!(lines[BOTTOM + 1].contains("-5"));
    }

    #[test]
    fn stage_5i_pie_shows_each_positive_slice_and_its_percentage() {
        let lines = preview(
            GraphType::Pie,
            &["A1..A3", "B1..B3"],
            &[
                ("A1", "North"),
                ("A2", "Zero"),
                ("A3", "South"),
                ("B1", "1e308"),
                ("B2", "-1"),
                ("B3", "1e308"),
            ],
        );
        assert!(lines[TOP].contains("North  50.0%"));
        assert!(lines[TOP + 1].contains("South  50.0%"));
        assert!(!lines.iter().any(|line| line.contains("Zero")));
        assert!(lines[12].chars().take(44).any(|ch| ch == '█'));
        assert!(lines[12].chars().take(44).any(|ch| ch == '▓'));
    }
}
