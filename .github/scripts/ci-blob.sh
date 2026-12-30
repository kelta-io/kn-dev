#!/usr/bin/env bash
# One object in the CI cache bucket (garage, on the runners' own network), over S3 with the AWS
# CLI the runner image ships (its curl, 7.68, has no SigV4). The Rust test shards fetch the
# nextest archive from here instead of from GitHub's artifact store, which every shard would
# pull through the homelab's internet link at once.
#
#   ci-blob.sh put <key> <file>       upload a file
#   ci-blob.sh get <key> <file>       download to a file
#   ci-blob.sh sweep <prefix> <days>  delete <prefix><YYYY-MM-DD>/… keys older than <days> days
#
# Reads CI_BLOB_ENDPOINT (http(s)://host:port), CI_BLOB_KEY_ID, CI_BLOB_SECRET and optionally
# CI_BLOB_BUCKET (default kn-ci-sccache) and CI_BLOB_REGION (default garage). The credentials
# reach the CLI in its environment, never in its arguments.
set -euo pipefail

: "${CI_BLOB_ENDPOINT:?CI_BLOB_ENDPOINT is required}"
: "${CI_BLOB_KEY_ID:?CI_BLOB_KEY_ID is required}"
: "${CI_BLOB_SECRET:?CI_BLOB_SECRET is required}"
bucket=${CI_BLOB_BUCKET:-kn-ci-sccache}

export AWS_ACCESS_KEY_ID="$CI_BLOB_KEY_ID" AWS_SECRET_ACCESS_KEY="$CI_BLOB_SECRET"
export AWS_DEFAULT_REGION="${CI_BLOB_REGION:-garage}" AWS_EC2_METADATA_DISABLED=true
export AWS_RETRY_MODE=standard AWS_MAX_ATTEMPTS=3 AWS_PAGER=""
# garage 1.0 refuses the CLI's default CRC checksums ("invalid checksum algorithm").
export AWS_REQUEST_CHECKSUM_CALCULATION=when_required AWS_RESPONSE_CHECKSUM_VALIDATION=when_required
unset AWS_PROFILE AWS_SESSION_TOKEN

s3() { aws --endpoint-url "$CI_BLOB_ENDPOINT" --cli-connect-timeout 10 "$@"; }

usage() { echo "usage: ci-blob.sh put|get <key> <file> | sweep <prefix> <days>" >&2; exit 2; }

[ $# -eq 3 ] || usage
case $1 in
  put) s3 s3 cp --only-show-errors --no-progress "$3" "s3://$bucket/$2" ;;
  get) s3 s3 cp --only-show-errors --no-progress "s3://$bucket/$2" "$3" ;;
  sweep)
    prefix=$2
    cutoff=$(date -u -d "$3 days ago" +%F 2>/dev/null || date -u -v "-$3d" +%F)
    # One page (1000 keys) a sweep is plenty: each run adds one key a shard group and sweeps.
    s3 s3api list-objects-v2 --bucket "$bucket" --prefix "$prefix" --max-items 1000 \
        --query 'Contents[].Key' --output text |
      tr '\t' '\n' |
      while IFS= read -r key; do
        [ -n "$key" ] && [ "$key" != None ] || continue
        day=${key#"$prefix"}
        day=${day%%/*}
        if [[ $day =~ ^[0-9]{4}-[0-9]{2}-[0-9]{2}$ && $day < $cutoff ]]; then
          s3 s3 rm --only-show-errors "s3://$bucket/$key" && echo "swept $key"
        fi
      done
    ;;
  *) usage ;;
esac
