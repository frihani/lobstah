#!/usr/bin/env bash
# Checks the dependency lists and that the domain crate stays no_std. See docs/DESIGN.md.
set -euo pipefail

domain=crates/lobstah-domain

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

domain_deps=$(dep_names lobstah-domain)
if [ -n "$domain_deps" ]; then
  echo "lobstah-domain must have no dependencies, found: $(echo "$domain_deps" | tr '\n' ' ')" >&2
  fail=1
fi

app_deps=$(dep_names lobstah-app)
if [ "$app_deps" != "lobstah-domain" ]; then
  echo "lobstah-app must depend on lobstah-domain only, found: $(echo "$app_deps" | tr '\n' ' ')" >&2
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
