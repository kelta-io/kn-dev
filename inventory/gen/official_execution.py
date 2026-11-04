"""Independent, stdlib-only verification of official execution receipts (Phase 2+)."""
from __future__ import annotations

import copy
import hashlib
import json

CHECKS = {"fixtures", "digests", "secretScan", "cleanup"}
SCOPE = ("phase", "topology", "run", "distribution", "commits", "workflow", "list")


def canonical(value):
    # The official schema has ASCII property names and integer-only numeric values.
    # Reject values whose Python/JavaScript encodings could differ rather than trust a hash.
    def walk(item):
        if isinstance(item, bool) or item is None:
            return
        if isinstance(item, int):
            if abs(item) > 9_007_199_254_740_991:
                raise ValueError("unsafe integer")
        elif isinstance(item, str):
            item.encode("utf-8")  # rejects unpaired surrogates
        elif isinstance(item, list):
            for child in item:
                walk(child)
        elif isinstance(item, dict):
            for key, child in item.items():
                if not isinstance(key, str) or not key.isascii():
                    raise ValueError("non-ASCII schema key")
                walk(child)
        else:
            raise ValueError("nonportable value")
    walk(value)
    return json.dumps(value, ensure_ascii=False, sort_keys=True, separators=(",", ":")).encode("utf-8")


def verify(run):
    """Raises ValueError for absent/pending/forged seals; historical P1 remains readable."""
    if "execution" not in run and "evaluationPassed" not in run and run.get("phase") == 1:
        return
    try:
        evaluated = not run["problems"] and all(not c["gate"] or c["outcome"] == "passed" for c in run["cases"])
        execution = run["execution"]
        receipt = execution["receipt"]
        checks = receipt["checks"]
        pending = copy.deepcopy(run)
        pending["passed"] = False
        pending["execution"] = {"status": "pending"}
        digest = hashlib.sha256(canonical(pending)).hexdigest()
        valid = (
            type(run["evaluationPassed"]) is bool and run["evaluationPassed"] == evaluated
            and set(execution) == {"status", "receipt"} and execution["status"] == "sealed"
            and set(receipt) == {"schema", "kind", "scope", "evaluationSha256", "checks"}
            and type(receipt["schema"]) is int and receipt["schema"] == 1
            and receipt["kind"] == "gate-execution-receipt"
            and set(checks) == CHECKS and all(type(v) is bool for v in checks.values())
            and receipt["scope"] == {key: run[key] for key in SCOPE}
            and receipt["evaluationSha256"] == digest
            and type(run["passed"]) is bool and run["passed"] == (evaluated and all(checks.values()))
        )
        if valid:
            return
    except (KeyError, TypeError, ValueError, UnicodeError):
        pass
    raise ValueError("official execution receipt is missing, invalid or inconsistent")
