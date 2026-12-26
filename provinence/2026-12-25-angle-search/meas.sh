L=""; for f in "$@"; do L="$L;$f"; done
GCODE="${L#;}" timeout 100 "$X" --ignored --nocapture measure_files </dev/null 2>&1 | grep 'over air' | sed 's/.*scratchpad.//;s/plate_//'
