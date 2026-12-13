//! Render a compact "year in running" summary as an HTML fragment from an
//! Apple Health SQLite silo. Styling lives in assets/css/main.css (`section.running`).

use std::fmt::Write as _;
use std::path::PathBuf;

use anyhow::{Context, Result};
use chrono::{Datelike, Utc};
use clap::{Parser, Subcommand};
use rusqlite::Connection;

mod parser;
mod schema;
mod util;

use util::{parse_apple_date, parse_elevation_meters};

#[derive(Parser)]
#[command(about = "Import the Apple Health export and render a year-in-running HTML fragment")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Import export.xml into a SQLite silo (overwritten if it exists)
    Import {
        /// Path to export.xml (inside apple_health_export/)
        xml: PathBuf,
        /// Output SQLite database path
        db: PathBuf,
    },
    /// Print an HTML fragment with a yearly running summary
    Tile {
        /// Path to the SQLite database produced by `import`
        #[arg(long)]
        db: PathBuf,
        /// Year to summarize (defaults to the current year)
        #[arg(long)]
        year: Option<i32>,
    },
}

struct Run {
    start: chrono::DateTime<chrono::FixedOffset>,
    duration_min: f64,
    distance_km: f64,
    energy_kcal: f64,
    elevation_m: Option<f64>,
}

#[derive(Default)]
struct Review {
    runs: u32,
    distance_km: f64,
    time_min: f64,
    energy_kcal: f64,
    longest_run_km: f64,
    biggest_climb_m: f64,
    fastest_5k_min: Option<f64>,
    months: [f64; 12],
    best_month: Option<(u32, f64)>,
    vo2max_sum: f64,
    vo2max_count: u32,
}

fn load_runs(conn: &Connection, year: i32) -> Result<Vec<Run>> {
    let mut stmt = conn.prepare(
        "SELECT w.start_date, w.duration, w.total_energy_burned,
                COALESCE((SELECT ws.sum FROM workout_statistics ws
                          WHERE ws.workout_id = w.id
                            AND ws.type = 'HKQuantityTypeIdentifierDistanceWalkingRunning'
                          ORDER BY ws.sum DESC LIMIT 1), w.total_distance, 0),
                COALESCE((SELECT ws.unit FROM workout_statistics ws
                          WHERE ws.workout_id = w.id
                            AND ws.type = 'HKQuantityTypeIdentifierDistanceWalkingRunning'
                          ORDER BY ws.sum DESC LIMIT 1), w.total_distance_unit, 'km'),
                (SELECT m.value FROM workout_metadata m
                  WHERE m.workout_id = w.id AND m.key = 'HKElevationAscended')
         FROM workouts w
         WHERE w.workout_activity_type = 'HKWorkoutActivityTypeRunning'",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, Option<f64>>(1)?.unwrap_or(0.0),
            row.get::<_, Option<f64>>(2)?.unwrap_or(0.0),
            row.get::<_, Option<f64>>(3)?.unwrap_or(0.0),
            row.get::<_, String>(4)?,
            row.get::<_, Option<String>>(5)?,
        ))
    })?;
    let mut out = Vec::new();
    for r in rows {
        let (start_s, duration_min, energy_kcal, dist, unit, elev) = r?;
        let Ok(start) = parse_apple_date(&start_s) else { continue };
        if start.year() != year {
            continue;
        }
        let distance_km = if unit.eq_ignore_ascii_case("mi") { dist * 1.609344 } else { dist };
        out.push(Run {
            start,
            duration_min,
            distance_km,
            energy_kcal,
            elevation_m: elev.as_deref().and_then(parse_elevation_meters),
        });
    }
    Ok(out)
}

fn load_vo2max(conn: &Connection, year: i32) -> Result<(f64, u32)> {
    let (sum, count): (Option<f64>, u32) = conn.query_row(
        "SELECT SUM(numeric_value), COUNT(*) FROM records
         WHERE type = 'HKQuantityTypeIdentifierVO2Max'
           AND substr(start_date, 1, 4) = ?1",
        [year.to_string()],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    Ok((sum.unwrap_or(0.0), count))
}

fn review(runs: &[Run]) -> Review {
    let mut r = Review::default();
    for run in runs {
        r.runs += 1;
        r.distance_km += run.distance_km;
        r.time_min += run.duration_min;
        r.energy_kcal += run.energy_kcal;
        r.longest_run_km = r.longest_run_km.max(run.distance_km);
        if let Some(e) = run.elevation_m {
            r.biggest_climb_m = r.biggest_climb_m.max(e);
        }
        if (4.75..=5.25).contains(&run.distance_km) {
            r.fastest_5k_min = Some(r.fastest_5k_min.map_or(run.duration_min, |b: f64| b.min(run.duration_min)));
        }
        r.months[run.start.month0() as usize] += run.distance_km;
    }
    r.best_month = r
        .months
        .iter()
        .enumerate()
        .filter(|(_, km)| **km > 0.0)
        .max_by(|a, b| a.1.partial_cmp(b.1).unwrap())
        .map(|(i, km)| (i as u32 + 1, *km));
    r
}

fn fmt_pace(min_per_km: f64) -> String {
    let mins = min_per_km.floor();
    let secs = ((min_per_km - mins) * 60.0).round();
    format!("{}:{:02}", mins as i64, secs as i64)
}

fn fmt_duration(minutes: f64) -> String {
    let total = (minutes * 60.0).round() as i64;
    format!("{}:{:02}", total / 60, total % 60)
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

const MONTH_LETTERS: [&str; 12] = ["J", "F", "M", "A", "M", "J", "J", "A", "S", "O", "N", "D"];

fn stat(label: &str, value: &str, unit: &str, sub: Option<&str>) -> String {
    let unit_span = if unit.is_empty() { String::new() } else { format!("<span class=\"run-stat-unit\">{}</span>", esc(unit)) };
    let mut s = format!(
        "<div class=\"run-stat\"><span class=\"run-stat-label\">{label}</span>\
         <span class=\"run-stat-value\">{value}{unit_span}</span>",
        label = esc(label),
        value = esc(value),
        unit_span = unit_span,
    );
    if let Some(sub) = sub {
        let _ = write!(s, "<span class=\"run-stat-sub\">{}</span>", esc(sub));
    }
    s.push_str("</div>");
    s
}

fn year_grid(year: i32, r: &Review, modifier: &str) -> String {
    let avg_pace = if r.distance_km > 0.0 { Some(r.time_min / r.distance_km) } else { None };
    let hours = r.time_min / 60.0;
    let fastest_5k_sub = r.fastest_5k_min.map(|d| format!("{} /km", fmt_pace(d / 5.0)));
    let time_sub = format!("{} min total", r.time_min.round() as i64);

    let avg_vo2max = (r.vo2max_count > 0).then(|| r.vo2max_sum / r.vo2max_count as f64);
    let vo2max_sub = (r.vo2max_count > 0).then(|| format!("{} readings", r.vo2max_count));
    let avg_run = if r.runs > 0 { r.distance_km / r.runs as f64 } else { 0.0 };
    let rows_vec = [
        stat("DISTANCE", &format!("{:.0}", r.distance_km), "km", None),
        stat("RUNS", &r.runs.to_string(), "runs", None),
        stat("TIME", &format!("{hours:.1}"), "hours", Some(&time_sub)),
        stat("AVG PACE", &avg_pace.map(fmt_pace).unwrap_or_else(|| "—".into()), "min/km", None),
        stat("LONGEST RUN", &format!("{:.1}", r.longest_run_km), "km", None),
        stat("AVG LENGTH", &format!("{avg_run:.1}"), "km", None),
        stat("BIGGEST CLIMB", &format!("{:.0}", r.biggest_climb_m), "m", Some("elevation gained")),
        stat("FASTEST 5K", &r.fastest_5k_min.map(fmt_duration).unwrap_or_else(|| "—".into()), "", fastest_5k_sub.as_deref()),
        stat(
            "VO₂MAX",
            &avg_vo2max.map(|v| format!("{v:.1}")).unwrap_or_else(|| "—".into()),
            "",
            vo2max_sub.as_deref(),
        ),
    ];
    let rows = rows_vec.concat();

    format!(
        "<div class=\"run-year-group{modifier}\"><h2 class=\"run-year\">{year} <span class=\"run-year-sub\">{runs} runs · {km:.0} km</span></h2><div class=\"run-stats\">{rows}</div></div>",
        year = year,
        runs = r.runs,
        km = r.distance_km,
    )
}

fn render_html(year: i32, r: &Review, prev_year: i32, p: &Review) -> String {

    let max_km = r.months.iter().cloned().fold(0.0_f64, f64::max).max(1.0);
    let best_idx = r.best_month.map(|(m, _)| (m - 1) as usize);
    let mut bars = String::new();
    for (i, km) in r.months.iter().enumerate() {
        let pct = km / max_km * 100.0;
        let best = Some(i) == best_idx;
        let _ = write!(
            bars,
            "<div class=\"run-bar{best}\" style=\"--h: {pct:.2}%\" title=\"{km:.0} km\"><span class=\"run-bar-value\">{value}</span><span class=\"run-bar-month\">{m}</span></div>",
            best = if best { " is-best" } else { "" },
            value = if best { format!("{km:.0} km") } else { String::new() },
            m = MONTH_LETTERS[i],
        );
    }

    format!(
        "{current}\n\
         <p class=\"run-chart-label\">DISTANCE PER MONTH — {year}</p>\n\
         <div class=\"run-chart\" role=\"img\" aria-label=\"Distance per month, {year}\">{bars}</div>\n\
         {previous}",
        current = year_grid(year, r, ""),
        previous = year_grid(prev_year, p, " run-year-group-prev"),
        year = year,
    )
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.cmd {
        Cmd::Import { xml, db } => {
            let stats = parser::import_file(&xml, &db)?;
            println!(
                "Import complete:\n  records:             {}\n  workouts:            {}\n  workout statistics:  {}\n  workout routes:      {}",
                stats.records, stats.workouts, stats.workout_statistics, stats.workout_routes,
            );
        }
        Cmd::Tile { db, year } => {
            let year = year.unwrap_or_else(|| Utc::now().year());
            let conn = Connection::open_with_flags(&db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .with_context(|| format!("opening {}", db.display()))?;
            let runs = load_runs(&conn, year)?;
            let mut r = review(&runs);
            let (vsum, vcount) = load_vo2max(&conn, year)?;
            r.vo2max_sum = vsum;
            r.vo2max_count = vcount;
            let prev_year = year - 1;
            let prev_runs = load_runs(&conn, prev_year)?;
            let mut p = review(&prev_runs);
            let (psum, pcount) = load_vo2max(&conn, prev_year)?;
            p.vo2max_sum = psum;
            p.vo2max_count = pcount;
            println!("{}", render_html(year, &r, prev_year, &p));
            eprintln!("running-tile: {year}: {} runs, {:.1} km", r.runs, r.distance_km);
        }
    }
    Ok(())
}
