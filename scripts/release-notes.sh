#!/bin/bash
# Prints the notes of one version from CHANGELOG.md, as a GitHub release
# shows them: the section under "## VERSION", up to the next section.
#
#   scripts/release-notes.sh 0.2.0
#
# Links into the repository are written out in full and pinned to the
# version's tag, since a release's text has no folder to be relative to.
# Prints nothing, and fails, if the changelog has no such section.
set -euo pipefail
cd "$(dirname "$0")/.."

version="${1:?usage: scripts/release-notes.sh VERSION}"
repository="${GITHUB_REPOSITORY:-Alex-vonAllmen/clawdive}"
base="https://github.com/$repository/blob/v$version"

notes="$(awk -v heading="## $version" '
    $0 == heading { inside = 1; next }
    inside && /^## / { exit }
    inside { print }
' CHANGELOG.md | sed -e "s#](\(docs/[^)]*\))#]($base/\1)#g" -e "s#](\(scripts/[^)]*\))#]($base/\1)#g" -e "s#](\(README\.md[^)]*\))#]($base/\1)#g" -e "s#](\(ROADMAP\.md[^)]*\))#]($base/\1)#g")"

# Without the blank lines at either end.
notes="$(printf '%s\n' "$notes" | sed -e '/./,$!d')"
if [ -z "$(printf '%s' "$notes" | tr -d '[:space:]')" ]; then
    echo "CHANGELOG.md has no section \"## $version\"." >&2
    exit 1
fi
printf '%s\n' "$notes"
