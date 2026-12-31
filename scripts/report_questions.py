"""Records and checks the answers of Ask's question set: see scripts/report-questions.sh."""

import argparse
import json
import os
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
RECORDINGS = ROOT / "kn-protocol/schemas/reporting/questions/recordings.json"
TEST = ["cargo", "nextest", "run", "-p", "core-reporting", "--features", "testing", "--lib", "--no-capture",
        "--cargo-quiet", "-E", "test(=ask::quality::replay)"]
# A question takes a pick, a draft and two repairs at most.
ROUNDS = 4
AT_ONCE = 6
TRIES = 4
TIMEOUT = 180


def replay(**env):
    """Runs the test; its output is the score."""
    ran = subprocess.run(TEST, cwd=ROOT, env={**os.environ, **env}, capture_output=True, text=True)
    return ran.returncode, ran.stdout + ran.stderr


def ask(base, key, request):
    """One call: its key and what the recording keeps of the answer, or what went wrong and None."""
    body = json.dumps(request["body"]).encode()
    headers = {**request["headers"], "content-type": "application/json", "x-api-key": key}
    for attempt in range(TRIES):
        call = urllib.request.Request(base + request["path"], data=body, headers=headers, method="POST")
        try:
            with urllib.request.urlopen(call, timeout=TIMEOUT) as answer:
                said = json.load(answer)
            break
        except urllib.error.HTTPError as error:
            # Its status only: a body may repeat what was sent.
            if error.code not in (429, 500, 502, 503, 529) or attempt == TRIES - 1:
                return f"{request['question']}: the provider answered {error.code}", None
            time.sleep(min(60, float(error.headers.get("retry-after") or 5 * 2**attempt)))
        except (urllib.error.URLError, TimeoutError):
            if attempt == TRIES - 1:
                return f"{request['question']}: the provider did not answer", None
            time.sleep(5)
    if said.get("stop_reason") not in ("end_turn", "stop_sequence"):
        return f"{request['question']}: the model stopped with {said.get('stop_reason')}", None
    usage = said["usage"]
    return request["key"], {
        "question": request["question"], "prompt": request["prompt"], "turn": request["turn"],
        "text": "".join(part["text"] for part in said["content"] if part["type"] == "text"),
        "inputTokens": usage["input_tokens"], "outputTokens": usage["output_tokens"],
    }


def record(only, base):
    named = os.environ.get("KN_ANTHROPIC_KEY_FILE")
    if not named:
        sys.exit("KN_ANTHROPIC_KEY_FILE names the file with the provider's key")
    key = Path(named).expanduser().read_text().strip()
    calls = 0
    env = {"KN_REPORT_QUESTIONS_ONLY": only} if only else {}
    for _ in range(ROUNDS):
        with tempfile.TemporaryDirectory() as folder:
            wanted = Path(folder) / "wanted.json"
            code, said = replay(KN_REPORT_QUESTIONS_WANTED=str(wanted), **env)
            if code or not wanted.exists():
                sys.exit(said[-6000:])
            requests = json.loads(wanted.read_text())
        if not requests:
            break
        print(f"asking {len(requests)}", flush=True)
        kept = json.loads(RECORDINGS.read_text())
        failed = []
        with ThreadPoolExecutor(AT_ONCE) as pool:
            for name, answer in pool.map(lambda own: ask(base, key, own), requests):
                calls += 1
                if answer:
                    kept["answers"][name] = answer
                else:
                    failed.append(name)
        text = json.dumps(kept, indent=2, ensure_ascii=False, sort_keys=True) + "\n"
        if key in text:
            sys.exit("an answer repeats the key: nothing was written")
        RECORDINGS.write_text(text)
        if failed:
            # The others are kept, so the next run asks only for these.
            sys.exit(f"{calls} calls were made\n" + "\n".join(failed))
    code, said = replay(**({} if only else {"KN_UPDATE_DOCS": "1"}), **env)
    print(said[said.find("running 1 test"):])
    print(f"{calls} calls were made")
    return code


def main():
    parser = argparse.ArgumentParser(prog="report-questions.sh")
    what = parser.add_mutually_exclusive_group(required=True)
    what.add_argument("--check", action="store_true")
    what.add_argument("--record", action="store_true")
    parser.add_argument("--only", help="the ids to try, separated by commas")
    parser.add_argument("--base-url", default="https://api.anthropic.com")
    given = parser.parse_args()
    if given.record:
        return record(given.only, given.base_url)
    code, said = replay()
    print(said[-6000:])
    return code


if __name__ == "__main__":
    sys.exit(main())
