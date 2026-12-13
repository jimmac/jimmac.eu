pub const SCHEMA: &str = r#"
CREATE TABLE meta (
    key   TEXT PRIMARY KEY,
    value TEXT
);

-- One row per <Record>. `value` keeps the raw string; `numeric_value` is
-- populated when the value parses as a float. Category-type records have
-- non-numeric values (e.g. HKCategoryValueSleepAnalysisAsleepCore).
CREATE TABLE records (
    id            INTEGER PRIMARY KEY,
    type          TEXT NOT NULL,
    unit          TEXT,
    value         TEXT,
    numeric_value REAL,
    source_name   TEXT,
    source_version TEXT,
    device        TEXT,
    creation_date TEXT,
    start_date    TEXT NOT NULL,
    end_date      TEXT NOT NULL
);

CREATE TABLE record_metadata (
    record_id INTEGER NOT NULL REFERENCES records(id) ON DELETE CASCADE,
    key       TEXT NOT NULL,
    value     TEXT
);

-- InstantaneousBeatsPerMinute children of HeartRateVariabilityMetadataList.
CREATE TABLE hrv_instantaneous_beats (
    record_id INTEGER NOT NULL REFERENCES records(id) ON DELETE CASCADE,
    bpm       REAL,
    time      TEXT
);

CREATE TABLE correlations (
    id             INTEGER PRIMARY KEY,
    type           TEXT NOT NULL,
    source_name    TEXT,
    source_version TEXT,
    device         TEXT,
    creation_date  TEXT,
    start_date     TEXT NOT NULL,
    end_date       TEXT NOT NULL
);

CREATE TABLE correlation_metadata (
    correlation_id INTEGER NOT NULL REFERENCES correlations(id) ON DELETE CASCADE,
    key            TEXT NOT NULL,
    value          TEXT
);

CREATE TABLE workouts (
    id                     INTEGER PRIMARY KEY,
    workout_activity_type  TEXT NOT NULL,
    duration               REAL,
    duration_unit          TEXT,
    total_distance         REAL,
    total_distance_unit    TEXT,
    total_energy_burned    REAL,
    total_energy_burned_unit TEXT,
    source_name            TEXT,
    source_version         TEXT,
    device                 TEXT,
    creation_date          TEXT,
    start_date             TEXT NOT NULL,
    end_date               TEXT NOT NULL
);

CREATE TABLE workout_metadata (
    workout_id INTEGER NOT NULL REFERENCES workouts(id) ON DELETE CASCADE,
    key        TEXT NOT NULL,
    value      TEXT
);

CREATE TABLE workout_events (
    id            INTEGER PRIMARY KEY,
    workout_id    INTEGER NOT NULL REFERENCES workouts(id) ON DELETE CASCADE,
    activity_id   INTEGER,               -- set when nested in a WorkoutActivity
    type          TEXT NOT NULL,
    date          TEXT,
    duration      REAL,
    duration_unit TEXT
);

CREATE TABLE workout_statistics (
    id          INTEGER PRIMARY KEY,
    workout_id  INTEGER NOT NULL REFERENCES workouts(id) ON DELETE CASCADE,
    activity_id INTEGER,
    type        TEXT NOT NULL,
    unit        TEXT,
    start_date  TEXT,
    end_date    TEXT,
    sum         REAL,
    average     REAL,
    minimum     REAL,
    maximum     REAL
);

CREATE TABLE workout_routes (
    id            INTEGER PRIMARY KEY,
    workout_id    INTEGER NOT NULL REFERENCES workouts(id) ON DELETE CASCADE,
    source_name   TEXT,
    source_version TEXT,
    creation_date TEXT,
    start_date    TEXT,
    end_date      TEXT,
    file_path     TEXT            -- path from <FileReference>, relative to export root
);

CREATE TABLE workout_zone_groups (
    id          INTEGER PRIMARY KEY,
    workout_id  INTEGER NOT NULL REFERENCES workouts(id) ON DELETE CASCADE,
    activity_id INTEGER,
    type        TEXT,
    source      TEXT,
    unit        TEXT,
    start_date  TEXT,
    end_date    TEXT
);

CREATE TABLE workout_zones (
    id             INTEGER PRIMARY KEY,
    zone_group_id  INTEGER NOT NULL REFERENCES workout_zone_groups(id) ON DELETE CASCADE,
    minimum        REAL,
    maximum        REAL,
    duration       REAL,
    duration_unit  TEXT
);

-- Apple's "annular rings" style daily summary.
CREATE TABLE activity_summaries (
    date_components    TEXT PRIMARY KEY,   -- YYYY-MM-DD
    active_energy_burned       REAL,
    active_energy_burned_goal  REAL,
    active_energy_burned_unit  TEXT,
    apple_exercise_time        REAL,
    apple_exercise_time_goal   REAL,
    apple_stand_hours          REAL,
    apple_stand_hours_goal     REAL,
    apple_move_time            REAL,
    apple_move_time_goal       REAL
);

-- Records nested inside a WorkoutActivity (e.g. lap segments).
CREATE TABLE workout_activities (
    id            INTEGER PRIMARY KEY,
    workout_id    INTEGER NOT NULL REFERENCES workouts(id) ON DELETE CASCADE,
    uuid          TEXT,
    start_date    TEXT,
    end_date      TEXT,
    duration      REAL,
    duration_unit TEXT
);

-- Anything we don't model explicitly (Audiogram, VisionPrescription,
-- ClinicalRecord, ...) lands here with its raw attributes as JSON-ish text.
CREATE TABLE other_elements (
    id     INTEGER PRIMARY KEY,
    kind   TEXT NOT NULL,
    attrs  TEXT NOT NULL
);
"#;

pub const INDEXES: &str = r#"
CREATE INDEX idx_records_type_start ON records(type, start_date);
CREATE INDEX idx_records_start ON records(start_date);
CREATE INDEX idx_record_metadata_record ON record_metadata(record_id);
CREATE INDEX idx_hrv_beats_record ON hrv_instantaneous_beats(record_id);
CREATE INDEX idx_correlations_type_start ON correlations(type, start_date);
CREATE INDEX idx_workouts_type_start ON workouts(workout_activity_type, start_date);
CREATE INDEX idx_workouts_start ON workouts(start_date);
CREATE INDEX idx_workout_metadata_workout ON workout_metadata(workout_id);
CREATE INDEX idx_workout_events_workout ON workout_events(workout_id);
CREATE INDEX idx_workout_statistics_workout ON workout_statistics(workout_id);
CREATE INDEX idx_workout_statistics_type ON workout_statistics(type);
CREATE INDEX idx_workout_routes_workout ON workout_routes(workout_id);
CREATE INDEX idx_workout_zone_groups_workout ON workout_zone_groups(workout_id);
CREATE INDEX idx_workout_zones_group ON workout_zones(zone_group_id);
CREATE INDEX idx_workout_activities_workout ON workout_activities(workout_id);
"#;
