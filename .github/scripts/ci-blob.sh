#!/usr/bin/env bash
# One object in the CI cache bucket (garage, on the runners' own network), over S3 with curl's
# SigV4. The Rust test shards fetch the nextest archive from here instead of from GitHub's
# artifact store, which every shard would pull through the homelab's internet link at once.
#
#   ci-blob.sh put <key> <file>     upload a file
#   ci-blob.sh get <key> <file>     download to a file
#   ci-blob.sh sweep <prefix> <days>  delete <prefix><YYYY-MM-DD>/… keys older than <days> days
#
# Reads CI_BLOB_ENDPOINT (http(s)://host:port), CI_BLOB_KEY_ID, CI_BLOB_SECRET and optionally
# CI_BLOB_BUCKET (default kn-ci-sccache) and CI_BLOB_REGION (default garage). The credentials
# reach curl on stdin, never in its arguments.
set -euo pipefail

: "${CI_BLOB_ENDPOINT:?CI_BLOB_ENDPOINT is required}"
: "${CI_BLOB_KEY_ID:?CI_BLOB_KEY_ID is required}"
: "${CI_BLOB_SECRET:?CI_BLOB_SECRET is required}"
bucket=${CI_BLOB_BUCKET:-kn-ci-sccache}
region=${CI_BLOB_REGION:-garage}
base="${CI_BLOB_ENDPOINT%/}/$bucket"

s3() {
  printf 'user = "%s:%s"\n' "$CI_BLOB_KEY_ID" "$CI_BLOB_SECRET" |
    curl --config - --fail-with-body --silent --show-error \
      --connect-timeout 10 --retry 3 --retry-connrefused --retry-delay 2 \
      --aws-sigv4 "aws:amz:$region:s3" -H "x-amz-content-sha256: UNSIGNED-PAYLOAD" "$@"
}

usage() { echo "usage: ci-blob.sh put|get <key> <file> | sweep <prefix> <days>" >&2; exit 2; }

[ $# -eq 3 ] || usage
case $1 in
  put) s3 --upload-file "$3" "$base/$2" -o /dev/null ;;
  get) s3 -o "$3" "$base/$2" ;;
  sweep)
    prefix=$2
    cutoff=$(date -u -d "$3 days ago" +%F)
    # One page (1000 keys) a sweep is plenty: each run adds one key and sweeps.
    s3 --get "$base" --data-urlencode "list-type=2" --data-urlencode "prefix=$prefix" |
      grep -o '<Key>[^<]*</Key>' | sed -e 's/<Key>//' -e 's#</Key>##' |
      while IFS= read -r key; do
        day=${key#"$prefix"}
        day=${day%%/*}
        if [[ $day =~ ^[0-9]{4}-[0-9]{2}-[0-9]{2}$ && $day < $cutoff ]]; then
          s3 -X DELETE "$base/$key" -o /dev/null && echo "swept $key"
        fi
      done
    ;;
  *) usage ;;
esac
