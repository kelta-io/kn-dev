#!/usr/bin/env bash
# The question set of Ask (kn-dev spec p11/03 R44, R45).
#   scripts/report-questions.sh --check              replays the recorded answers; calls no model
#   scripts/report-questions.sh --record [--only a,b] asks the model for each answer that is missing
# --record costs money and sends only the made-up workspace of kn-protocol/schemas/reporting/questions/.
# It reads the provider's key from the file that KN_ANTHROPIC_KEY_FILE names, and nothing prints it.
# Without --only it then writes reports/p11/ask-quality.md: read what does not pass before you commit.
set -euo pipefail
cd "$(dirname "$0")/.."
exec python3 scripts/report_questions.py "$@"
