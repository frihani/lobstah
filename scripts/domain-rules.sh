#!/usr/bin/env bash
# Checks the layer rules: dependency lists between crates, and that lobstah-core stays no_std.
set -euo pipefail

domain=crates/lobstah-core

# Prints the dependency names of workspace package $1, one per line, read from cargo metadata.
metadata=$(cargo metadata --no-deps --format-version 1 --offline | tr -d '\n')
dep_names() {
  printf '%s' "$metadata" | sed 's/{"name":"/\
@@/g' | awk -v pkg="$1" '
    /^@@/ {
      n = substr($0, 3); sub(/".*/, "", n)
      if ($0 ~ /^@@[^"]*","version":/) { in_pkg = (n == pkg); next }
      if (in_pkg) print n
    }
  '
}

fail=0

domain_deps=$(dep_names lobstah-core)
if [ -n "$domain_deps" ]; then
  echo "lobstah-core must have no dependencies, found: $(echo "$domain_deps" | tr '\n' ' ')" >&2
  fail=1
fi

app_deps=$(dep_names lobstah-tasks)
if [ "$app_deps" != "lobstah-core" ]; then
  echo "lobstah-tasks must depend on lobstah-core only, found: $(echo "$app_deps" | tr '\n' ' ')" >&2
  fail=1
fi

# The import crate may use core, tasks, database and tmux, and no other workspace crate.
import_bad=$(dep_names lobstah-import | grep '^lobstah' | grep -vxE 'lobstah-(core|tasks|database|tmux)' || true)
if [ -n "$import_bad" ]; then
  echo "lobstah-import may depend on core, tasks, database and tmux only, found: $(echo "$import_bad" | tr '\n' ' ')" >&2
  fail=1
fi

# The Telegram crate may use core and no other workspace crate.
telegram_bad=$(dep_names lobstah-telegram | grep '^lobstah' | grep -vxE 'lobstah-core' || true)
if [ -n "$telegram_bad" ]; then
  echo "lobstah-telegram may depend on lobstah-core only, found: $(echo "$telegram_bad" | tr '\n' ' ')" >&2
  fail=1
fi

# No library crate may depend on the tool.
for dir in crates/*/; do
  pkg=$(basename "$dir")
  if dep_names "$pkg" | grep -qx 'lobstah'; then
    echo "$pkg must not depend on the lobstah tool." >&2
    fail=1
  fi
done

# The e2e suite runs a binary and depends on no workspace crate.
e2e_deps=$(dep_names lobstah-e2e | grep '^lobstah' || true)
if [ -n "$e2e_deps" ]; then
  echo "lobstah-e2e must depend on no workspace crate, found: $(echo "$e2e_deps" | tr '\n' ' ')" >&2
  fail=1
fi

# The first line that is not blank and not a // or //! comment must be the attribute.
first_code=$(awk '
  { l = $0; sub(/^[ \t]+/, "", l) }
  l == "" || l ~ /^\/\// { next }
  { print; exit }
' "$domain/src/lib.rs")
if [ "$first_code" != '#![no_std]' ]; then
  echo "$domain/src/lib.rs must open with #![no_std] as its first line after blanks and // or //! comments; a /* block comment before it fails." >&2
  fail=1
fi

# A line with extern crate std must follow a #[cfg(test)] line.
std_hits=$(find "$domain/src" -name '*.rs' | sort | while IFS= read -r f; do
  awk '
    /extern crate std/ && prev != "#[cfg(test)]" { print FILENAME ":" FNR }
    { prev = $0; gsub(/^[ \t]+|[ \t]+$/, "", prev) }
  ' "$f"
done)
if [ -n "$std_hits" ]; then
  echo "$std_hits" | while IFS= read -r h; do
    echo "$h: extern crate std brings the standard library back; only #[cfg(test)] may precede it." >&2
  done
  fail=1
fi

exit "$fail"
