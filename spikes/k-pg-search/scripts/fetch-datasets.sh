#!/usr/bin/env bash
# Downloads the BEIR SciFact and NFCorpus datasets into data/<name>/ (gitignored).
# The archives are untrusted data: each is unpacked into its own empty directory and only
# ever read by SQL COPY. No script or interpreter runs from inside data/.
source "$(dirname "$0")/lib.sh"
base="https://public.ukp.informatik.tu-darmstadt.de/thakur/BEIR/datasets"
mkdir -p "$K_DATA"
for ds in scifact nfcorpus; do
  if [[ -s "$K_DATA/$ds/corpus.jsonl" ]]; then continue; fi
  rm -rf "${K_DATA:?}/$ds" "$K_DATA/$ds.zip"
  curl -fsSL "$base/$ds.zip" -o "$K_DATA/$ds.zip"
  mkdir "$K_DATA/$ds.unpack"
  unzip -q "$K_DATA/$ds.zip" -d "$K_DATA/$ds.unpack"
  mv "$K_DATA/$ds.unpack/$ds" "$K_DATA/$ds"
  rmdir "$K_DATA/$ds.unpack"
done
# Recorded on the first spike run; a mismatch means the upstream archive changed.
sha256sum "$K_DATA"/scifact.zip "$K_DATA"/nfcorpus.zip | sed "s#$K_DATA/##"
