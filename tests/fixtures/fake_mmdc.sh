#!/bin/sh
# Stand-in for mmdc in tests. Files in the script's own directory drive it:
#   output     copied to the path given with -o
#   exit_code  when present, print `stderr` (if present) and exit with this code
#   counter    number of runs, written by this script
#   args       arguments of the last run, one per line, written by this script
set -eu

dir=$(dirname "$0")

count=0
if [ -f "$dir/counter" ]; then
  count=$(cat "$dir/counter")
fi
printf '%s' "$((count + 1))" > "$dir/counter"
printf '%s\n' "$@" > "$dir/args"

if [ -f "$dir/exit_code" ]; then
  if [ -f "$dir/stderr" ]; then
    cat "$dir/stderr" >&2
  fi
  exit "$(cat "$dir/exit_code")"
fi

out=""
while [ "$#" -gt 0 ]; do
  if [ "$1" = "-o" ]; then
    out="$2"
    shift 2
  else
    shift
  fi
done
cp "$dir/output" "$out"
