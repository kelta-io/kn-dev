#!/usr/bin/env bash
# Builds results/summary.md from .work/{totals,disk,steps}.tsv.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
work="${KN_WORK:-$(dirname "$here")/.work}"   # KN_WORK=prod/.work for the clone runs

echo "# Conversion runs"
echo
echo "| run | public s | tenant s | WAL public MB | WAL tenant MB | db MB before | peak extra disk MB | pg_wal MB start / peak |"
echo "|---|---|---|---|---|---|---|---|"
join -t $'\t' <(sort "$work/totals.tsv") <(sort "$work/disk.tsv") | awk -F'\t' '
  {printf "| %s | %s | %s | %s | %s | %.0f | %s | %s / %s |\n", $1, $2, $3, $4, $5, $6 / 1048576, $7, $8, $9}'
echo
echo "Longest single-table exclusive lock (ALTER for A, swap for B; per phase):"
echo
echo "| run | phase | step | table | ms | WAL MB |"
echo "|---|---|---|---|---|---|"
awk -F'\t' '($4 == "alter table" || $4 == "swap") {k = $1 "\t" $3; if ($7 + 0 > m[k] + 0) {m[k] = $7; s[k] = $4; r[k] = $5; w[k] = $8}}
  END {for (k in m) {split(k, a, "\t"); printf "| %s | %s | %s | %s | %s | %.0f |\n", a[1], a[2], s[k], r[k], m[k], w[k] / 1048576}}' "$work/steps.tsv" | sort
echo
echo "Step totals (ms, WAL MB):"
echo
echo "| run | phase | step | ms | WAL MB |"
echo "|---|---|---|---|---|"
awk -F'\t' '$5 == "" {printf "| %s | %s | %s | %s | %.0f |\n", $1, $3, $4, $7, $8 / 1048576}' "$work/steps.tsv"
echo
echo "Longest FK VALIDATE / plain ADD per run (ms; VALIDATE holds SHARE UPDATE EXCLUSIVE, plain ADD holds SHARE ROW EXCLUSIVE on both tables):"
echo
echo "| run | phase | step | constraint | ms |"
echo "|---|---|---|---|---|"
awk -F'\t' '($4 == "validate FK" || $4 == "add FK plain") {k = $1 "\t" $3; if ($7 + 0 > m[k] + 0) {m[k] = $7; s[k] = $4; r[k] = $5}}
  END {for (k in m) {split(k, a, "\t"); printf "| %s | %s | %s | %s | %s |\n", a[1], a[2], s[k], r[k], m[k]}}' "$work/steps.tsv" | sort
echo
echo "Five slowest tables per run (A: alter; B: copy + build indexes + swap):"
echo
echo "| run | table | ms |"
echo "|---|---|---|"
awk -F'\t' '($4 == "alter table" || $4 == "copy" || $4 == "build indexes" || $4 == "swap") && $3 == "public" {t[$1 "\t" $5] += $7}
  END {for (k in t) {split(k, a, "\t"); printf "%s\t%s\t%.0f\n", a[1], a[2], t[k]}}' "$work/steps.tsv" \
  | sort -t $'\t' -k1,1 -k3,3nr | awk -F'\t' '{c[$1]++; if (c[$1] <= 5) printf "| %s | %s | %s |\n", $1, $2, $3}'
