#!/bin/bash
# Regenerate the running tile from the Apple Health export and refresh the
# running section in now.html.
#
# The 2.3 GB export.xml is imported into a SQLite silo once and cached next to
# the export; the silo is rebuilt only when export.xml is newer.
set -euo pipefail

SITE_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
HEALTH_DIR="${HEALTH_EXPORT_DIR:-/home/jimmac/Documents/pers/health/2026/export/apple_health_export}"
EXPORT_XML="$HEALTH_DIR/export.xml"
DB="${HEALTH_DB:-/home/jimmac/Documents/pers/health/2026/apple_health.db}"
YEAR="${RUNNING_YEAR:-$(date +%Y)}"

# 1. (Re)build the SQLite silo if missing or stale.
if [[ ! -f "$DB" || "$EXPORT_XML" -nt "$DB" ]]; then
  if [[ ! -f "$EXPORT_XML" ]]; then
    echo "error: export not found at $EXPORT_XML" >&2
    exit 1
  fi
  echo "Importing $EXPORT_XML -> $DB (this can take a few minutes)..."
  cargo run --release --manifest-path "$SITE_DIR/scripts/running-tile/Cargo.toml" -- import "$EXPORT_XML" "$DB"
else
  echo "Silo $DB is up to date."
fi

RUNNING_HTML="$(cargo run --release --quiet --manifest-path "$SITE_DIR/scripts/running-tile/Cargo.toml" -- \
  tile --db "$DB" --year "$YEAR")"

# 3. Splice the running section into now.html between the markers.
python3 - "$SITE_DIR/now.html" "$YEAR" "$RUNNING_HTML" <<'EOF'
import pathlib, sys

path, year, fragment = pathlib.Path(sys.argv[1]), sys.argv[2], sys.argv[3]
text = path.read_text()

section = f"""  <!-- running:start -->
  <section class="running">
    <h2 class="title" id="running"><a href="#running">Running</a></h2>
    <p>I maintain my <a href="https://youtu.be/8FF4Yz2OgP0?si=uU93Gu9iFbWRP2zM&t=148">shitty body</a> by running frequently&hellip;</p>
{fragment}
  </section>
  <!-- running:end -->"""

start = text.find("<!-- running:start -->")
end = text.find("<!-- running:end -->")
if start != -1 and end != -1:
    start = text.rfind("\n", 0, start) + 1  # include any leading indentation on the marker line
    end += len("<!-- running:end -->")
    text = text[:start] + section + text[end:]
else:
    # first run: insert before the backburner section
    anchor = '  <section class="backburner">'
    if anchor not in text:
        sys.exit("error: could not find insertion point in now.html")
    text = text.replace(anchor, section + "\n\n" + anchor, 1)

path.write_text(text)
print(f"now.html updated ({path})")
EOF
