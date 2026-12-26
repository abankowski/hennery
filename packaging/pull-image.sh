#!/bin/sh
# Pull one pinned public image before the step that runs it. Docker Hub and
# gcr.io refuse an anonymous pull now and then (a 502, or "unauthorized:
# authentication required"); only the pull is retried, so the step that uses
# the image still runs once. Four waits (5, 10, 20, 40 s) bound this to about
# two minutes. No credentials and no login: whatever DOCKER_CONFIG the caller
# has stays. Release publication is never retried by anything; this only pulls.
# Usage: pull-image.sh REPOSITORY[:TAG]@sha256:DIGEST
set -eu
image=$1
digest=${image##*@sha256:}
case "$digest" in *[!0-9a-f]*) digest= ;; esac
if [ "$digest" = "$image" ] || [ ${#digest} -ne 64 ]; then
    echo "refusing to pull an image not pinned by digest: $image" >&2
    exit 1
fi
waits='5 10 20 40'
attempts=$(($(echo "$waits" | wc -w) + 1))
attempt=1
first=$(mktemp)
last=$(mktemp)
trap 'rm -f "$first" "$last"' EXIT
for wait in $waits end; do
    if docker pull "$image" 2> "$last"; then
        exit 0
    fi
    [ -s "$first" ] || cp "$last" "$first"
    [ "$wait" != end ] || break
    echo "pull attempt $attempt of $attempts for $image failed: $(tail -n 1 "$last"); retrying in $wait s" >&2
    sleep "$wait"
    attempt=$((attempt + 1))
done
echo "giving up on $image after $attempts pull attempts; the first error was:" >&2
cat "$first" >&2
exit 1
