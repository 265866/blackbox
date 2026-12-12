#!/usr/bin/env bash
set -euo pipefail

: "${STAGING:?}" "${DIST:?}" "${VERSION:?}" "${TARGET:?}" "${BINARY:?}" "${NOTICES:?}"
stem="blackbox-$VERSION-$TARGET"
payload="$STAGING/$stem"
mkdir "$payload"
cp "$BINARY" "$payload/blackbox.exe"
cp LICENSE-MIT LICENSE-APACHE "$NOTICES" "$payload/"
{
  printf "> This file's links and images are relative to https://github.com/265866/blackbox/tree/v%s.\n\n" "$VERSION"
  if [ "$(head -c 3 README.md | od -An -tx1 | tr -d ' \n')" = efbbbf ]; then
    tail -c +4 README.md
  else
    cat README.md
  fi
} > "$payload/README.md"

# Both downloads use exactly the same files. Only the portable ZIP has a top-level folder.
(cd "$STAGING" && 7z a -tzip "$DIST/$stem.zip" "$stem")
mv "$payload"/* "$STAGING/"
rmdir "$payload"
