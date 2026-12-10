#!/usr/bin/env bash
# Checks the layer rules: dependency lists between crates, and that lobstah-core stays no_std.
set -euo pipefail

domain=crates/lobstah-core

# Prints the dependency names of workspace package $1, one per line, read from cargo metadata.
metadata=$(cargo metadata --no-deps --format-version 1 --offline | tr -d '\n')
fake_mode=0
fake_deps=''
fake_pkgs=''
dep_names() {
  if [ "$fake_mode" = 1 ]; then
    printf '%s\n' "$fake_deps" | awk -v pkg="$1" '$1 == pkg { print $2 }'
    return
  fi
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

# The approved map: each crate and the workspace crates it may depend on. The tool may use all.
rules='
lobstah-core:
lobstah-delivery:lobstah-core
lobstah-tasks:lobstah-core
lobstah-telegram:lobstah-core lobstah-delivery
lobstah-slack:lobstah-core lobstah-delivery
lobstah-chat:lobstah-core lobstah-tasks lobstah-delivery
lobstah-database:lobstah-core lobstah-tasks
lobstah-tmux:lobstah-core lobstah-tasks
lobstah-claude:lobstah-rpc
lobstah-rpc:
lobstah-import:lobstah-core lobstah-tasks lobstah-database lobstah-tmux
lobstah-e2e:
'

# Prints the workspace package names, one per line.
pkg_names() {
  if [ "$fake_mode" = 1 ]; then
    printf '%s\n' "$fake_pkgs"
    return
  fi
  printf '%s' "$metadata" | sed 's/{"name":"/\
@@/g' | awk '/^@@[^"]*","version":/ { n = substr($0, 3); sub(/".*/, "", n); print n }'
}

# Prints one line per rule broken: a forbidden workspace dependency, any dependency of core,
# a tasks list other than core, or a workspace package that is not in the table.
check_map() {
  local line pkg allowed dep bad=0 deps known
  while IFS= read -r line; do
    [ -n "$line" ] || continue
    pkg=${line%%:*}
    allowed=${line#*:}
    for dep in $(dep_names "$pkg" | grep '^lobstah' || true); do
      case " $allowed " in
        *" $dep "*) ;;
        *)
          echo "$pkg must not depend on $dep (allowed: ${allowed:-none})." >&2
          bad=1
          ;;
      esac
    done
  done <<<"$rules"
  deps=$(dep_names lobstah-core)
  if [ -n "$deps" ]; then
    echo "lobstah-core must have no dependencies, found: $(echo "$deps" | tr '\n' ' ')" >&2
    bad=1
  fi
  deps=$(dep_names lobstah-tasks)
  if [ "$deps" != "lobstah-core" ]; then
    echo "lobstah-tasks must depend on lobstah-core only, found: $(echo "$deps" | tr '\n' ' ')" >&2
    bad=1
  fi
  known=$(printf '%s\n' "$rules" | sed 's/:.*//')
  for pkg in $(pkg_names); do
    [ "$pkg" = lobstah ] && continue
    if ! printf '%s\n' "$known" | grep -qx "$pkg"; then
      echo "$pkg is a workspace package with no row in the layers table." >&2
      bad=1
    fi
  done
  return "$bad"
}

# Proves the rules fail: each broken edge below must print its expected line.
self_test() {
  local edge pkg dep out rc=0 base='lobstah-tasks lobstah-core'
  fake_mode=1
  fake_pkgs=$(printf '%s\n' "$rules" | sed 's/:.*//')
  fake_deps=$base
  check_map 2>/dev/null || { echo "layers self-test: a clean map failed." >&2; rc=1; }
  for edge in \
    lobstah-delivery:lobstah-tasks lobstah-tasks:lobstah-delivery lobstah-telegram:lobstah-database \
    lobstah-telegram:lobstah-tasks lobstah-telegram:lobstah-slack lobstah-slack:lobstah-telegram \
    lobstah-chat:lobstah-telegram lobstah-chat:lobstah-database lobstah-chat:lobstah-tmux \
    lobstah-database:lobstah-delivery lobstah-tmux:lobstah-database lobstah-claude:lobstah-tasks \
    lobstah-rpc:lobstah-core lobstah-core:lobstah-delivery; do
    pkg=${edge%%:*}
    dep=${edge#*:}
    fake_deps="$base
$pkg $dep"
    if out=$(check_map 2>&1); then
      echo "layers self-test: $pkg -> $dep was accepted." >&2
      rc=1
    else
      case "$out" in
        "$pkg must not depend on $dep "*) ;;
        *) echo "layers self-test: $pkg -> $dep gave: $out" >&2; rc=1 ;;
      esac
    fi
  done
  fake_deps="$base
lobstah-core serde"
  if out=$(check_map 2>&1); then
    echo "layers self-test: an external dependency on core was accepted." >&2
    rc=1
  else
    case "$out" in
      "lobstah-core must have no dependencies, found: serde"*) ;;
      *) echo "layers self-test: core -> serde gave: $out" >&2; rc=1 ;;
    esac
  fi
  fake_deps="$base
lobstah-tasks serde"
  if out=$(check_map 2>&1); then
    echo "layers self-test: an external dependency on tasks was accepted." >&2
    rc=1
  else
    case "$out" in
      "lobstah-tasks must depend on lobstah-core only, found: lobstah-core serde"*) ;;
      *) echo "layers self-test: tasks -> serde gave: $out" >&2; rc=1 ;;
    esac
  fi
  fake_deps=$base
  fake_pkgs="$fake_pkgs
lobstah-mystery"
  if out=$(check_map 2>&1); then
    echo "layers self-test: an unknown package was accepted." >&2
    rc=1
  else
    case "$out" in
      "lobstah-mystery is a workspace package with no row"*) ;;
      *) echo "layers self-test: unknown package gave: $out" >&2; rc=1 ;;
    esac
  fi
  fake_mode=0
  return "$rc"
}

self_test || fail=1

check_map || fail=1

# No library crate may depend on the tool.
for dir in crates/*/; do
  pkg=$(basename "$dir")
  if dep_names "$pkg" | grep -qx 'lobstah'; then
    echo "$pkg must not depend on the lobstah tool." >&2
    fail=1
  fi
done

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
