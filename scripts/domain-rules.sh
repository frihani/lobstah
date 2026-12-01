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

if ! grep -q '^#!\[no_std\]$' "$domain/src/lib.rs"; then
  echo "$domain/src/lib.rs must contain the line #![no_std]." >&2
  fail=1
fi

exit "$fail"
