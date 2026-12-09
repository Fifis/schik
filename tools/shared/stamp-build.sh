#!/bin/sh
# Trunk post-build hook: writes the build stamp into the footer of the staged index.html, then generates the language
# pages and the neutral entry from it with localise.py.
# Stops first if a JSON file of the application still holds an unreviewed «!TODO: » string.
# Synchronised from reconciler/shared/ by sync-shared.sh: edit it there, not in an application's tools/shared/.
#
# Trunk.toml runs it from the application's root folder, where Cargo.toml and .git lie:
#   [[hooks]]  stage = "post_build"  command = "sh"  command_arguments = ["tools/shared/stamp-build.sh"]
# The page carries <span data-build-stamp>…</span>; its content becomes
#   «{{footer.build}} <version> · <date> <time> · <commit>», where the commit has a «+» when the working tree has
# uncommitted changes, followed by «{{footer.debug}}» for debug builds (`trunk serve`, `trunk build` without --release).
# The two placeholders are then filled in each page's language by localise.py.
set -eu

# Unreviewed interface text: a catalogue value that begins with «!TODO: » was written for the owner to read and has
# not yet been approved, so no page is built from it. ripgrep honours .gitignore and therefore skips target/ and dist/.
if rg --files-with-matches --fixed-strings --glob '*.json' '!TODO: ' .; then
  echo "stamp-build: the files above contain unreviewed strings marked «!TODO: »; review them, remove the marker" >&2
  exit 1
fi

html="$TRUNK_STAGING_DIR/index.html"

# The first `version = "…"` line of Cargo.toml is the [package] version.
version=$(sed -n 's/^version *= *"\([^"]*\)".*/\1/p' Cargo.toml | head -n 1)
# Date and time of the build in Luxembourg (CET/CEST, whichever applies on that day), to the minute, so that several
# builds on the same day can be told apart.
when=$(TZ=Europe/Luxembourg date '+%F %H:%M')
if commit=$(git rev-parse --short HEAD 2>/dev/null); then
  if ! git diff --quiet HEAD -- 2>/dev/null; then
    commit="$commit+"
  fi
else
  commit="—"
fi

stamp="{{footer.build}} $version · $when · $commit"
if [ "${TRUNK_PROFILE:-release}" != "release" ]; then
  stamp="$stamp {{footer.debug}}"
fi

# Replace only the contents of the marked span; the rest of the page is left exactly as Trunk wrote it.
sed -i "s|<span data-build-stamp>[^<]*</span>|<span data-build-stamp>$stamp</span>|" "$html"

# The language pages are generated here, rather than by a second hook, so that they always follow the stamp.
python3 tools/shared/localise.py
