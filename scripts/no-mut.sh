#!/usr/bin/env bash
# Scans crates/*/src, crates/*/tests, tools/*/src and tools/*/tests for `let mut`, `mut` parameters and `mut` patterns, and skips `&mut`.
# A line is accepted when it, or the line above, carries `// no-mut: <reason>`.
set -euo pipefail

found=$(find crates/*/src crates/*/tests tools/*/src tools/*/tests -name '*.rs' | sort | while read -r file; do
  awk -v file="$file" '
    {
      code = $0
      sub(/\/\/.*/, "", code)
      gsub(/&('"'"'[a-z_]+ +)?mut +/, "", code)
      if (code ~ /(^|[^[:alnum:]_])mut +[a-z_(]/) {
        if ($0 !~ /\/\/ no-mut: +[^ ]/ && prev !~ /\/\/ no-mut: +[^ ]/) {
          print file ":" NR ":" $0
        }
      }
      prev = $0
    }' "$file"
done)

if [ -n "$found" ]; then
  echo "$found"
  echo 'A "mut" binding needs a rewrite or a "// no-mut: <reason>" marker.' >&2
  exit 1
fi
