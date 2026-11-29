//! Numeric, financial, and calendar calculations for Lotus formulas.

use std::cell::Cell;
use std::hash::{BuildHasher, RandomState};

use chrono::{Datelike, Days, Local, NaiveDate, Timelike};

use super::CalcValue::{self, Number, Text};

const SECONDS_PER_DAY: f64 = 86_400.0;
const FAKE_LEAP_DAY: u32 = 60;
const LAST_DATE: u32 = 73_050;

pub(super) fn random() -> f64 {
    thread_local! {
        static STATE: Cell<u64> = Cell::new(RandomState::new().hash_one(()));
    }
    STATE.with(|state| {
        let next = state.get().wrapping_add(0x9e37_79b9_7f4a_7c15);
        state.set(next);
        let mut bits = (next ^ (next >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        bits = (bits ^ (bits >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        bits ^= bits >> 31;
        (bits >> 11) as f64 / (1_u64 << 53) as f64
    })
}

fn epoch() -> NaiveDate {
    NaiveDate::from_ymd_opt(1899, 12, 31).unwrap()
}

fn serial_date(year: u32, month: u32, day: u32) -> Option<u32> {
    if !(1900..=9999).contains(&year) {
        return None;
    }
    if (year, month, day) == (1900, 2, 29) {
        return Some(FAKE_LEAP_DAY);
    }
    let date = NaiveDate::from_ymd_opt(year as i32, month, day)?;
    let days = (date - epoch()).num_days() as u32;
    Some(days + u32::from(days >= FAKE_LEAP_DAY))
}

fn whole(n: f64) -> Option<u32> {
    (n >= 0.0 && n <= f64::from(u32::MAX)).then_some(n as u32)
}

fn integer(n: f64) -> Option<u32> {
    if n.fract() == 0.0 { whole(n) } else { None }
}

pub(super) fn date(args: &[CalcValue]) -> Option<CalcValue> {
    let [Number(year), Number(month), Number(day)] = args else {
        return None;
    };
    let year = integer(*year)?;
    if year > 199 {
        return None;
    }
    serial_date(year + 1900, integer(*month)?, integer(*day)?)
        .map(|serial| Number(f64::from(serial)))
}

pub(super) fn date_value(args: &[CalcValue]) -> Option<CalcValue> {
    let [Text(text)] = args else {
        return None;
    };
    let mut parts = text
        .split([' ', '-', '/', ','])
        .filter(|part| !part.is_empty());
    let (a, b, c) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    let month_name = |name: &str| {
        const MONTHS: [&str; 12] = [
            "january",
            "february",
            "march",
            "april",
            "may",
            "june",
            "july",
            "august",
            "september",
            "october",
            "november",
            "december",
        ];
        MONTHS
            .iter()
            .position(|month| {
                month.eq_ignore_ascii_case(name) || month[..3].eq_ignore_ascii_case(name)
            })
            .map(|index| index as u32 + 1)
    };
    let (year, month, day) = if let Some(month) = month_name(b) {
        (c.parse().ok()?, month, a.parse().ok()?)
    } else if let Some(month) = month_name(a) {
        (c.parse().ok()?, month, b.parse().ok()?)
    } else if a.len() == 4 {
        (a.parse().ok()?, b.parse().ok()?, c.parse().ok()?)
    } else {
        (c.parse().ok()?, a.parse().ok()?, b.parse().ok()?)
    };
    let year: u32 = if year < 100 { year + 1900 } else { year };
    serial_date(year, month, day)
        .filter(|&serial| serial <= LAST_DATE)
        .map(|serial| Number(f64::from(serial)))
}

pub(super) fn date_part(args: &[CalcValue], part: fn(u32, u32, u32) -> u32) -> Option<CalcValue> {
    let [Number(serial)] = args else {
        return None;
    };
    let serial = whole(*serial)?;
    if !(1..=LAST_DATE).contains(&serial) {
        return None;
    }
    let (year, month, day) = match serial {
        FAKE_LEAP_DAY => (1900, 2, 29),
        _ => {
            let days = serial - u32::from(serial > FAKE_LEAP_DAY);
            let date = epoch().checked_add_days(Days::new(u64::from(days)))?;
            (date.year() as u32, date.month(), date.day())
        }
    };
    Some(Number(f64::from(part(year, month, day))))
}

pub(super) fn time(args: &[CalcValue]) -> Option<CalcValue> {
    let [Number(hour), Number(minute), Number(second)] = args else {
        return None;
    };
    let (hour, minute, second) = (integer(*hour)?, integer(*minute)?, integer(*second)?);
    (hour < 24 && minute < 60 && second < 60)
        .then(|| Number(f64::from(3600 * hour + 60 * minute + second) / SECONDS_PER_DAY))
}

pub(super) fn time_part(args: &[CalcValue], part: fn(u32) -> u32) -> Option<CalcValue> {
    let [Number(serial)] = args else {
        return None;
    };
    if *serial < 0.0 {
        return None;
    }
    // Recover whole seconds lost when a time fraction is added to a calendar date.
    let seconds = serial.fract() * SECONDS_PER_DAY;
    let tolerance = serial.max(1.0) * f64::EPSILON * SECONDS_PER_DAY;
    let rounded = seconds.round();
    let seconds = if rounded - seconds <= tolerance && rounded < SECONDS_PER_DAY {
        rounded
    } else {
        seconds
    };
    Some(Number(f64::from(part(seconds as u32))))
}

pub(super) fn now() -> f64 {
    let now = Local::now();
    let days = serial_date(now.year() as u32, now.month(), now.day()).unwrap_or_default();
    f64::from(days) + f64::from(now.num_seconds_from_midnight()) / SECONDS_PER_DAY
}

fn annuity(args: &[CalcValue], calculate: fn(f64, f64, f64, f64) -> f64) -> Option<CalcValue> {
    let [Number(amount), Number(rate), Number(term)] = args else {
        return None;
    };
    if *rate <= -1.0 {
        return None;
    }
    let growth = term * rate.ln_1p();
    Some(CalcValue::finite(calculate(*amount, *rate, *term, growth)))
}

pub(super) fn payment(args: &[CalcValue]) -> Option<CalcValue> {
    annuity(args, |principal, rate, term, growth| {
        if rate == 0.0 {
            principal / term
        } else {
            principal * (rate / -(-growth).exp_m1())
        }
    })
}

pub(super) fn present_value(args: &[CalcValue]) -> Option<CalcValue> {
    annuity(args, |payment, rate, term, growth| {
        let factor = if rate == 0.0 {
            term
        } else {
            -(-growth).exp_m1() / rate
        };
        payment * factor
    })
}

pub(super) fn future_value(args: &[CalcValue]) -> Option<CalcValue> {
    annuity(args, |payment, rate, term, growth| {
        let factor = if rate == 0.0 {
            term
        } else {
            growth.exp_m1() / rate
        };
        payment * factor
    })
}

pub(super) fn straight_line(args: &[CalcValue]) -> Option<CalcValue> {
    let [Number(cost), Number(salvage), Number(life)] = args else {
        return None;
    };
    (*life > 0.0).then(|| CalcValue::finite((cost - salvage) / life))
}

pub(super) fn sum_of_years(args: &[CalcValue]) -> Option<CalcValue> {
    let [Number(cost), Number(salvage), Number(life), Number(period)] = args else {
        return None;
    };
    (*period >= 1.0 && *period <= *life).then(|| {
        CalcValue::finite((cost - salvage) * ((life - period + 1.0) / life) / ((life + 1.0) / 2.0))
    })
}

pub(super) fn double_declining(args: &[CalcValue]) -> Option<CalcValue> {
    let [Number(cost), Number(salvage), Number(life), Number(period)] = args else {
        return None;
    };
    if cost < salvage || *life <= 2.0 || *period < 1.0 {
        return None;
    }
    let rate = 2.0 / life;
    let book = cost * (1.0 - rate).powf(period - 1.0);
    Some(Number((book * rate).min(book - salvage).max(0.0)))
}

#[derive(Default)]
pub(super) struct Variance {
    mean: f64,
    squared_deviations: f64,
}

impl Variance {
    pub(super) fn add(&mut self, value: f64, count: u32) {
        let delta = value - self.mean;
        self.mean += delta / f64::from(count);
        self.squared_deviations += delta * (value - self.mean);
    }

    pub(super) fn population(&self, count: u32) -> f64 {
        self.squared_deviations / f64::from(count)
    }
}

pub(super) fn net_present_value(rate: f64, flows: &[(i32, f64)]) -> CalcValue {
    let mut discounted = 0.0;
    let mut next = flows.last().map_or(0, |&(period, _)| period);
    for &(period, flow) in flows.iter().rev() {
        discounted = discounted / (1.0 + rate).powi(next - period) + flow;
        next = period;
    }
    CalcValue::finite(discounted / (1.0 + rate).powi(next + 1))
}

pub(super) fn internal_rate(guess: f64, flows: &[(i32, f64)]) -> CalcValue {
    if !flows.iter().any(|&(_, flow)| flow.is_sign_positive())
        || !flows.iter().any(|&(_, flow)| flow.is_sign_negative())
    {
        return CalcValue::Err;
    }
    let scale = flows.iter().map(|(_, flow)| flow.abs()).fold(0.0, f64::max);
    let first = flows.first().unwrap().0;
    let last = flows.last().unwrap().0;
    // Work in ln(1 + rate) and factor out the largest discount term to avoid overflow.
    let evaluate = |rate: f64| {
        let anchor = if rate < 0.0 { last } else { first };
        let mut sum = 0.0;
        let mut magnitude = 0.0;
        let mut derivative = 0.0;
        for &(period, flow) in flows {
            let discount = f64::from(anchor - period);
            let term = flow / scale * (rate * discount).exp();
            sum += term;
            magnitude += term.abs();
            derivative += term * discount;
        }
        (sum, derivative, magnitude)
    };

    let start = guess.ln_1p();
    let mut rate = start;
    for _ in 0..32 {
        let (sum, derivative, magnitude) = evaluate(rate);
        if sum.abs() <= magnitude * 1e-12 {
            return CalcValue::finite(rate.exp_m1());
        }
        let next = rate - sum / derivative;
        if !next.is_finite() || !(-37.0..=710.0).contains(&next) || next == rate {
            break;
        }
        rate = next;
    }

    let start_sum = evaluate(start).0;
    for step in 0..14 {
        let distance = 0.125 * 2_f64.powi(step);
        for end in [(start - distance).max(-37.0), (start + distance).min(710.0)] {
            if evaluate(end).0.signum() == start_sum.signum() {
                continue;
            }
            let (mut near, mut far) = (start, end);
            for _ in 0..64 {
                let middle = f64::midpoint(near, far);
                let (sum, _, magnitude) = evaluate(middle);
                if sum.abs() <= magnitude * 1e-12 || middle == near || middle == far {
                    return CalcValue::finite(middle.exp_m1());
                }
                if sum.signum() == start_sum.signum() {
                    near = middle;
                } else {
                    far = middle;
                }
            }
            return CalcValue::finite(f64::midpoint(near, far).exp_m1());
        }
    }
    CalcValue::Err
}
