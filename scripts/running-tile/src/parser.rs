use std::collections::HashMap;
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

use anyhow::{Context, Result};
use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;
use rusqlite::{params, Connection};

use crate::schema::{INDEXES, SCHEMA};

/// Apple's export contains the illegal XML 1.0 byte 0x0B (vertical tab);
/// strip it on the fly so the XML reader never sees it.
struct SanitizingReader<R: Read> {
    inner: R,
}

impl<R: Read> Read for SanitizingReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        loop {
            let n = self.inner.read(buf)?;
            if n == 0 {
                return Ok(0);
            }
            let mut w = 0;
            for r in 0..n {
                if buf[r] != 0x0B {
                    buf[w] = buf[r];
                    w += 1;
                }
            }
            if w > 0 {
                return Ok(w);
            }
        }
    }
}

#[derive(Default, Debug)]
pub struct ImportStats {
    pub records: u64,
    pub hrv_beats: u64,
    pub correlations: u64,
    pub workouts: u64,
    pub workout_events: u64,
    pub workout_statistics: u64,
    pub workout_routes: u64,
    pub workout_zone_groups: u64,
    pub workout_zones: u64,
    pub workout_activities: u64,
    pub activity_summaries: u64,
    pub other_elements: u64,
}

enum Frame {
    /// <Record> — id is 0 when the record is nested inside a <Correlation>
    /// or <Workout> (Apple duplicates those at top level, so skip them).
    Record { id: i64 },
    HrvList { record_id: i64 },
    Correlation { id: i64 },
    Workout { id: i64 },
    WorkoutActivity { workout_id: i64, id: i64 },
    WorkoutRoute { id: i64 },
    ZoneGroup { id: i64 },
    /// Unrecognized element whose children we should ignore.
    Skip,
}

fn sibling_workout_id(stack: &[Frame]) -> Option<i64> {
    stack.iter().rev().find_map(|f| match f {
        Frame::Workout { id } => Some(*id),
        Frame::WorkoutActivity { workout_id, .. } => Some(*workout_id),
        _ => None,
    })
}

fn attrs_of(e: &BytesStart, decoder: quick_xml::Decoder) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for attr in e.attributes().flatten() {
        let key = String::from_utf8_lossy(attr.key.as_ref()).into_owned();
        let value = attr
            .decode_and_unescape_value(decoder)
            .map(|v| v.into_owned())
            .unwrap_or_default();
        map.insert(key, value);
    }
    map
}

fn f64_attr(map: &HashMap<String, String>, key: &str) -> Option<f64> {
    map.get(key).and_then(|v| v.parse::<f64>().ok())
}

fn s(map: &HashMap<String, String>, key: &str) -> Option<String> {
    map.get(key).cloned()
}

fn inside_correlated_or_workout(stack: &[Frame]) -> bool {
    stack
        .iter()
        .any(|f| matches!(f, Frame::Correlation { .. } | Frame::Workout { .. }))
}

fn nearest_record_id(stack: &[Frame]) -> Option<i64> {
    stack.iter().rev().find_map(|f| match f {
        Frame::Record { id } if *id != 0 => Some(*id),
        _ => None,
    })
}

fn nearest_zone_group_id(stack: &[Frame]) -> Option<i64> {
    stack.iter().rev().find_map(|f| match f {
        Frame::ZoneGroup { id } => Some(*id),
        _ => None,
    })
}

fn current_activity_id(stack: &[Frame]) -> Option<i64> {
    stack.iter().rev().find_map(|f| match f {
        Frame::WorkoutActivity { id, .. } => Some(*id),
        _ => None,
    })
}

pub fn import_file(xml_path: &Path, db_path: &Path) -> Result<ImportStats> {
    if db_path.exists() {
        std::fs::remove_file(db_path)
            .with_context(|| format!("removing existing {}", db_path.display()))?;
    }
    let mut conn = Connection::open(db_path).context("opening sqlite database")?;
    conn.execute_batch("PRAGMA journal_mode = MEMORY; PRAGMA synchronous = OFF;")?;
    conn.execute_batch(SCHEMA).context("creating schema")?;
    conn.execute_batch("BEGIN")?;

    let file = File::open(xml_path)
        .with_context(|| format!("opening {}", xml_path.display()))?;
    let reader = SanitizingReader { inner: file };
    let mut xml = Reader::from_reader(BufReader::with_capacity(8 * 1024 * 1024, reader));
    xml.config_mut().check_end_names = false;

    let mut stats = ImportStats::default();
    let mut stack: Vec<Frame> = Vec::new();
    let mut buf = Vec::with_capacity(64 * 1024);
    let mut pending_commit: u64 = 0;

    macro_rules! maybe_commit {
        () => {{
            pending_commit += 1;
            if pending_commit >= 200_000 {
                conn.execute_batch("COMMIT; BEGIN")?;
                pending_commit = 0;
                eprintln!(
                    "… {} records, {} workouts so far",
                    stats.records, stats.workouts
                );
            }
        }};
    }

    loop {
        buf.clear();
        match xml.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let name = String::from_utf8_lossy(e.name().as_ref()).into_owned();
                handle_element(
                    &mut conn, &mut stats, &mut stack, &name, &e, &xml, true,
                )?;
                maybe_commit!();
            }
            Ok(Event::Empty(e)) => {
                let name = String::from_utf8_lossy(e.name().as_ref()).into_owned();
                handle_element(
                    &mut conn, &mut stats, &mut stack, &name, &e, &xml, false,
                )?;
                maybe_commit!();
            }
            Ok(Event::End(_)) => {
                stack.pop();
            }
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(err) => {
                return Err(anyhow::anyhow!("XML parse error: {err}"));
            }
        }
    }

    conn.execute_batch("COMMIT")?;
    eprintln!("Building indexes…");
    conn.execute_batch(INDEXES).context("creating indexes")?;
    conn.execute_batch("ANALYZE")?;
    Ok(stats)
}

fn handle_element(
    conn: &mut Connection,
    stats: &mut ImportStats,
    stack: &mut Vec<Frame>,
    name: &str,
    e: &BytesStart,
    xml: &Reader<BufReader<SanitizingReader<File>>>,
    is_start: bool,
) -> Result<()> {
    let decoder = xml.decoder();
    let push = |stack: &mut Vec<Frame>, frame: Frame| {
        if is_start {
            stack.push(frame);
        }
    };
    let skip = |stack: &mut Vec<Frame>| push(stack, Frame::Skip);

    match name {
        "ExportDate" => {
            let a = attrs_of(e, decoder);
            if let Some(v) = s(&a, "value") {
                conn.execute(
                    "INSERT INTO meta(key, value) VALUES('export_date', ?1)
                     ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                    params![v],
                )?;
            }
            skip(stack);
        }
        "Me" => {
            let a = attrs_of(e, decoder);
            for (k, v) in &a {
                conn.execute(
                    "INSERT INTO meta(key, value) VALUES(?1, ?2)
                     ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                    params![format!("me.{k}"), v],
                )?;
            }
            skip(stack);
        }
        "Record" => {
            if inside_correlated_or_workout(stack) {
                // Duplicated at top level by Apple — don't double count.
                skip(stack);
                return Ok(());
            }
            let a = attrs_of(e, decoder);
            let value = s(&a, "value");
            let numeric = value.as_deref().and_then(|v| v.parse::<f64>().ok());
            conn.execute(
                "INSERT INTO records(type, unit, value, numeric_value, source_name,
                    source_version, device, creation_date, start_date, end_date)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
                params![
                    s(&a, "type").unwrap_or_default(),
                    s(&a, "unit"),
                    value,
                    numeric,
                    s(&a, "sourceName"),
                    s(&a, "sourceVersion"),
                    s(&a, "device"),
                    s(&a, "creationDate"),
                    s(&a, "startDate").unwrap_or_default(),
                    s(&a, "endDate").unwrap_or_default(),
                ],
            )?;
            let id = conn.last_insert_rowid();
            stats.records += 1;
            push(stack, Frame::Record { id });
        }
        "HeartRateVariabilityMetadataList" => {
            let record_id = nearest_record_id(stack).unwrap_or(0);
            push(stack, Frame::HrvList { record_id });
        }
        "InstantaneousBeatsPerMinute" => {
            if let Some(Frame::HrvList { record_id }) = stack.last() {
                let a = attrs_of(e, decoder);
                conn.execute(
                    "INSERT INTO hrv_instantaneous_beats(record_id, bpm, time) VALUES (?1,?2,?3)",
                    params![record_id, f64_attr(&a, "bpm"), s(&a, "time")],
                )?;
                stats.hrv_beats += 1;
            }
            skip(stack);
        }
        "MetadataEntry" => {
            let a = attrs_of(e, decoder);
            let key = s(&a, "key").unwrap_or_default();
            let value = s(&a, "value");
            match stack.last() {
                Some(Frame::Record { id }) if *id != 0 => {
                    conn.execute(
                        "INSERT INTO record_metadata(record_id, key, value) VALUES (?1,?2,?3)",
                        params![id, key, value],
                    )?;
                }
                Some(Frame::Correlation { id }) => {
                    conn.execute(
                        "INSERT INTO correlation_metadata(correlation_id, key, value) VALUES (?1,?2,?3)",
                        params![id, key, value],
                    )?;
                }
                Some(Frame::Workout { id })
                | Some(Frame::WorkoutActivity { workout_id: id, .. }) => {
                    conn.execute(
                        "INSERT INTO workout_metadata(workout_id, key, value) VALUES (?1,?2,?3)",
                        params![id, key, value],
                    )?;
                }
                _ => {}
            }
            skip(stack);
        }
        "Correlation" => {
            let a = attrs_of(e, decoder);
            conn.execute(
                "INSERT INTO correlations(type, source_name, source_version, device,
                    creation_date, start_date, end_date)
                 VALUES (?1,?2,?3,?4,?5,?6,?7)",
                params![
                    s(&a, "type").unwrap_or_default(),
                    s(&a, "sourceName"),
                    s(&a, "sourceVersion"),
                    s(&a, "device"),
                    s(&a, "creationDate"),
                    s(&a, "startDate").unwrap_or_default(),
                    s(&a, "endDate").unwrap_or_default(),
                ],
            )?;
            let id = conn.last_insert_rowid();
            stats.correlations += 1;
            push(stack, Frame::Correlation { id });
        }
        "Workout" => {
            let a = attrs_of(e, decoder);
            conn.execute(
                "INSERT INTO workouts(workout_activity_type, duration, duration_unit,
                    total_distance, total_distance_unit, total_energy_burned,
                    total_energy_burned_unit, source_name, source_version, device,
                    creation_date, start_date, end_date)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)",
                params![
                    s(&a, "workoutActivityType").unwrap_or_default(),
                    f64_attr(&a, "duration"),
                    s(&a, "durationUnit"),
                    f64_attr(&a, "totalDistance"),
                    s(&a, "totalDistanceUnit"),
                    f64_attr(&a, "totalEnergyBurned"),
                    s(&a, "totalEnergyBurnedUnit"),
                    s(&a, "sourceName"),
                    s(&a, "sourceVersion"),
                    s(&a, "device"),
                    s(&a, "creationDate"),
                    s(&a, "startDate").unwrap_or_default(),
                    s(&a, "endDate").unwrap_or_default(),
                ],
            )?;
            let id = conn.last_insert_rowid();
            stats.workouts += 1;
            push(stack, Frame::Workout { id });
        }
        "WorkoutActivity" => {
            if let Some(workout_id) = sibling_workout_id(stack) {
                let a = attrs_of(e, decoder);
                conn.execute(
                    "INSERT INTO workout_activities(workout_id, uuid, start_date, end_date,
                        duration, duration_unit) VALUES (?1,?2,?3,?4,?5,?6)",
                    params![
                        workout_id,
                        s(&a, "uuid"),
                        s(&a, "startDate"),
                        s(&a, "endDate"),
                        f64_attr(&a, "duration"),
                        s(&a, "durationUnit"),
                    ],
                )?;
                let id = conn.last_insert_rowid();
                stats.workout_activities += 1;
                push(stack, Frame::WorkoutActivity { workout_id, id });
            } else {
                skip(stack);
            }
        }
        "WorkoutEvent" => {
            if let Some(workout_id) = sibling_workout_id(stack) {
                let a = attrs_of(e, decoder);
                let activity_id = current_activity_id(stack);
                conn.execute(
                    "INSERT INTO workout_events(workout_id, activity_id, type, date,
                        duration, duration_unit) VALUES (?1,?2,?3,?4,?5,?6)",
                    params![
                        workout_id,
                        activity_id,
                        s(&a, "type").unwrap_or_default(),
                        s(&a, "date"),
                        f64_attr(&a, "duration"),
                        s(&a, "durationUnit"),
                    ],
                )?;
                stats.workout_events += 1;
            }
            skip(stack);
        }
        "WorkoutStatistics" => {
            if let Some(workout_id) = sibling_workout_id(stack) {
                let a = attrs_of(e, decoder);
                let activity_id = current_activity_id(stack);
                conn.execute(
                    "INSERT INTO workout_statistics(workout_id, activity_id, type, unit,
                        start_date, end_date, sum, average, minimum, maximum)
                     VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
                    params![
                        workout_id,
                        activity_id,
                        s(&a, "type").unwrap_or_default(),
                        s(&a, "unit"),
                        s(&a, "startDate"),
                        s(&a, "endDate"),
                        f64_attr(&a, "sum"),
                        f64_attr(&a, "average"),
                        f64_attr(&a, "minimum"),
                        f64_attr(&a, "maximum"),
                    ],
                )?;
                stats.workout_statistics += 1;
            }
            skip(stack);
        }
        "WorkoutRoute" => {
            if let Some(workout_id) = sibling_workout_id(stack) {
                let a = attrs_of(e, decoder);
                conn.execute(
                    "INSERT INTO workout_routes(workout_id, source_name, source_version,
                        creation_date, start_date, end_date) VALUES (?1,?2,?3,?4,?5,?6)",
                    params![
                        workout_id,
                        s(&a, "sourceName"),
                        s(&a, "sourceVersion"),
                        s(&a, "creationDate"),
                        s(&a, "startDate"),
                        s(&a, "endDate"),
                    ],
                )?;
                let id = conn.last_insert_rowid();
                stats.workout_routes += 1;
                push(stack, Frame::WorkoutRoute { id });
            } else {
                skip(stack);
            }
        }
        "FileReference" => {
            if let Some(Frame::WorkoutRoute { id }) = stack.last() {
                let a = attrs_of(e, decoder);
                conn.execute(
                    "UPDATE workout_routes SET file_path = ?1 WHERE id = ?2",
                    params![s(&a, "path"), id],
                )?;
            }
            skip(stack);
        }
        "WorkoutZoneGroup" => {
            if let Some(workout_id) = sibling_workout_id(stack) {
                let a = attrs_of(e, decoder);
                let activity_id = current_activity_id(stack);
                conn.execute(
                    "INSERT INTO workout_zone_groups(workout_id, activity_id, type, source,
                        unit, start_date, end_date) VALUES (?1,?2,?3,?4,?5,?6,?7)",
                    params![
                        workout_id,
                        activity_id,
                        s(&a, "type"),
                        s(&a, "source"),
                        s(&a, "unit"),
                        s(&a, "startDate"),
                        s(&a, "endDate"),
                    ],
                )?;
                let id = conn.last_insert_rowid();
                stats.workout_zone_groups += 1;
                push(stack, Frame::ZoneGroup { id });
            } else {
                skip(stack);
            }
        }
        "WorkoutZone" => {
            if let Some(zone_group_id) = nearest_zone_group_id(stack) {
                let a = attrs_of(e, decoder);
                conn.execute(
                    "INSERT INTO workout_zones(zone_group_id, minimum, maximum, duration,
                        duration_unit) VALUES (?1,?2,?3,?4,?5)",
                    params![
                        zone_group_id,
                        f64_attr(&a, "minimum"),
                        f64_attr(&a, "maximum"),
                        f64_attr(&a, "duration"),
                        s(&a, "durationUnit"),
                    ],
                )?;
                stats.workout_zones += 1;
            }
            skip(stack);
        }
        "ActivitySummary" => {
            let a = attrs_of(e, decoder);
            conn.execute(
                "INSERT INTO activity_summaries(date_components, active_energy_burned,
                    active_energy_burned_goal, active_energy_burned_unit,
                    apple_exercise_time, apple_exercise_time_goal,
                    apple_stand_hours, apple_stand_hours_goal,
                    apple_move_time, apple_move_time_goal)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)
                 ON CONFLICT(date_components) DO UPDATE SET
                    active_energy_burned = excluded.active_energy_burned,
                    active_energy_burned_goal = excluded.active_energy_burned_goal,
                    active_energy_burned_unit = excluded.active_energy_burned_unit,
                    apple_exercise_time = excluded.apple_exercise_time,
                    apple_exercise_time_goal = excluded.apple_exercise_time_goal,
                    apple_stand_hours = excluded.apple_stand_hours,
                    apple_stand_hours_goal = excluded.apple_stand_hours_goal,
                    apple_move_time = excluded.apple_move_time,
                    apple_move_time_goal = excluded.apple_move_time_goal",
                params![
                    s(&a, "dateComponents").unwrap_or_default(),
                    f64_attr(&a, "activeEnergyBurned"),
                    f64_attr(&a, "activeEnergyBurnedGoal"),
                    s(&a, "activeEnergyBurnedUnit"),
                    f64_attr(&a, "appleExerciseTime"),
                    f64_attr(&a, "appleExerciseTimeGoal"),
                    f64_attr(&a, "appleStandHours"),
                    f64_attr(&a, "appleStandHoursGoal"),
                    f64_attr(&a, "appleMoveTime"),
                    f64_attr(&a, "appleMoveTimeGoal"),
                ],
            )?;
            stats.activity_summaries += 1;
            skip(stack);
        }
        "Audiogram" | "VisionPrescription" | "ClinicalRecord" => {
            let a = attrs_of(e, decoder);
            let attrs_json = a
                .iter()
                .map(|(k, v)| format!("{:?}:{:?}", k, v))
                .collect::<Vec<_>>()
                .join(",");
            conn.execute(
                "INSERT INTO other_elements(kind, attrs) VALUES (?1,?2)",
                params![name, attrs_json],
            )?;
            stats.other_elements += 1;
            skip(stack);
        }
        _ => skip(stack),
    }
    Ok(())
}
