#!/bin/sh
# Looks for files that must never be in this repository: firmware, dumps, sounds, keys, and anything else
# that isn't text. Checks what git tracks, or would.
set -u
cd "$(dirname "$0")" || exit 2
bad=$(mktemp) || exit 2
trap 'rm -f "$bad"' EXIT
git ls-files --cached --others --exclude-standard | while IFS= read -r file; do
    [ -f "$file" ] || continue
    case $(printf %s "$file" | tr '[:upper:]' '[:lower:]') in
        files/* | *.bin | *.img | *.rom | *.wav | *.aif | *.aiff | *.pcm | *.tr8s | *.tr8smem | *.key | *.pem | *tr8s_up*)
            echo "$file: not allowed here" ;;
    esac
    if [ -s "$file" ] && ! LC_ALL=C grep -Iq . "$file"; then echo "$file: not a text file"; fi
    if grep -q -e '-----BEGIN .*PRIVATE KEY' "$file" && [ "$file" != check-files.sh ]; then echo "$file: holds a key"; fi
done > "$bad"
if [ -s "$bad" ]; then cat "$bad"; exit 1; fi
echo "No files that shouldn't be here."
