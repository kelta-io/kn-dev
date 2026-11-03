"""Strict exact-main Formula WASM producer/SDK byte identity evidence (p2/16, p2/39)."""
from datetime import datetime, timezone
import hashlib
import json

from candidate_artifacts import MAX_ZIP, unpack
from candidate_ci import checkouts
from distribution import Problem, SHA

REPOSITORY = 'kelta-io/kn-core'
WORKFLOW = '.github/workflows/formula-wasm.yml'
CHECK = 'Exact WASM conformance'
CODE = {'core_formula_wasm.js', 'core_formula_wasm.d.ts', 'core_formula_wasm_bg.wasm',
        'core_formula_wasm_bg.wasm.d.ts'}
SDK_FILES = CODE | {'manifest.json', 'conformance.json'}
FILES = SDK_FILES | {'package.json'}
VECTORS = {'java-unit.vectors.json': 44, 'probes.vectors.json': 91,
           'shared-parity.vectors.json': 92, 'ts-unit.vectors.json': 138}


def object_of(files, name):
    try:
        if len(files[name]) > 256 * 1024:
            raise ValueError()
        def unique(pairs):
            result = {}
            for key, item in pairs:
                if key in result:
                    raise ValueError()
                result[key] = item
            return result
        value = json.loads(files[name], object_pairs_hook=unique)
        if not isinstance(value, dict):
            raise ValueError()
        return value
    except (KeyError, ValueError, UnicodeDecodeError, TypeError):
        raise Problem(f'formula artifact has invalid {name}') from None


def verify_bundle(files, commit):
    if (not isinstance(commit, str) or not SHA.fullmatch(commit) or not isinstance(files, dict) or
        set(files) != FILES or any(type(value) is not bytes for value in files.values())):
        raise Problem('formula bundle requires exact source and complete bounded membership')
    manifest = object_of(files, 'manifest.json')
    if set(manifest) != {'sourceCommit', 'engineVersion', 'tzdbVersion', 'rustc', 'wasmBindgen',
                         'files', 'wasmBytes', 'totalVectors'}:
        raise Problem('formula manifest has an unsupported shape')
    if (manifest['sourceCommit'] != commit or manifest['engineVersion'] != '1.0.0' or
        manifest['tzdbVersion'] != '2026e' or not isinstance(manifest['rustc'], str) or
        not manifest['rustc'].startswith('rustc 1.99.1 (') or
        manifest['wasmBindgen'] != 'wasm-bindgen 0.2.130'):
        raise Problem('formula artifact source or pinned engine/toolchain differs')
    hashes = {name: hashlib.sha256(files[name]).hexdigest() for name in sorted(CODE)}
    if manifest['files'] != hashes:
        raise Problem('formula code bytes differ from the conformance manifest')
    wasm = files['core_formula_wasm_bg.wasm']
    if (not wasm.startswith(b'\x00asm\x01\x00\x00\x00') or type(manifest['wasmBytes']) is not int or
        manifest['wasmBytes'] != len(wasm) or type(manifest['totalVectors']) is not int or
        manifest['totalVectors'] != sum(VECTORS.values())):
        raise Problem('formula WASM size, format or fixed-vector count differs')
    report = object_of(files, 'conformance.json')
    if (set(report) != {'passed', 'failureCount', 'diagnostics', 'files'} or
        report['passed'] is not True or type(report['failureCount']) is not int or
        report['failureCount'] != 0 or report['diagnostics'] != [] or
        not isinstance(report['files'], list) or len(report['files']) != len(VECTORS)):
        raise Problem('formula conformance did not pass the complete fixed corpus')
    totals = {}
    for row in report['files']:
        if (not isinstance(row, dict) or set(row) != {'file', 'total', 'passed'} or
            not isinstance(row['file'], str) or row['file'] in totals or
            type(row['total']) is not int or type(row['passed']) is not int or
            row['total'] != row['passed']):
            raise Problem('formula conformance corpus is incomplete or duplicated')
        totals[row['file']] = row['total']
    if totals != VECTORS or object_of(files, 'package.json') != {'type': 'module', 'private': True}:
        raise Problem('formula conformance corpus or private ESM wrapper differs')
    return {'sourceCommit': commit, 'engineVersion': manifest['engineVersion'],
            'tzdbVersion': manifest['tzdbVersion'], 'files': hashes,
            'wasmBytes': len(wasm), 'totalVectors': sum(totals.values())}


def timestamp(value):
    try:
        if not isinstance(value, str):
            raise ValueError()
        parsed = datetime.fromisoformat(value.replace('Z', '+00:00'))
        if parsed.utcoffset() != timezone.utc.utcoffset(parsed):
            raise ValueError()
        return parsed
    except (ValueError, TypeError):
        raise Problem('formula artifact lacks valid authoritative attempt timestamps') from None


def read(actions, commit, run_id, artifact_id):
    if (actions.repo != REPOSITORY or not isinstance(commit, str) or not SHA.fullmatch(commit) or
        type(run_id) is not int or type(artifact_id) is not int or min(run_id, artifact_id) < 1):
        raise Problem('formula evidence requires exact Core source and positive run/artifact IDs')
    run = actions.get(f'actions/runs/{run_id}')
    if (run.get('id') != run_id or run.get('repository', {}).get('full_name') != REPOSITORY or
        run.get('head_repository', {}).get('full_name') != REPOSITORY or
        run.get('path', '').split('@', 1)[0] != WORKFLOW or run.get('event') != 'push' or
        run.get('head_branch') != 'main' or run.get('head_sha') != commit or
        run.get('status') != 'completed' or run.get('conclusion') != 'success' or
        type(run.get('run_attempt')) is not int or run['run_attempt'] < 1):
        raise Problem('formula artifact requires successful exact-source trusted main-push conformance')
    actions.main_history(commit)
    source_ci = actions.verify(commit, {'ci / Rust'})
    attempt = run['run_attempt']
    jobs = actions.pages(f'actions/runs/{run_id}/attempts/{attempt}/jobs', 'jobs')
    if not jobs or any(job.get('status') != 'completed' or job.get('conclusion') not in ('success', 'skipped') for job in jobs):
        raise Problem('formula producer attempt has unfinished or unsuccessful jobs')
    selected = [job for job in jobs if job.get('name') == CHECK]
    if (len(selected) != 1 or selected[0].get('conclusion') != 'success' or
        selected[0].get('run_id') != run_id or selected[0].get('run_attempt') != attempt or
        type(selected[0].get('id')) is not int or selected[0]['id'] < 1):
        raise Problem('formula artifact requires the exact successful conformance job attempt')
    job = selected[0]
    if checkouts(actions.get(f"actions/jobs/{job['id']}/logs", raw=True)) != {commit}:
        raise Problem('formula producer actual checkout differs from selected source')
    artifacts = actions.pages(f'actions/runs/{run_id}/artifacts', 'artifacts')
    selected = [artifact for artifact in artifacts if artifact.get('id') == artifact_id]
    if (len(selected) != 1 or selected[0].get('expired') is not False or
        selected[0].get('name') != f'formula-wasm-{commit}' or
        type(selected[0].get('size_in_bytes')) is not int or
        not 0 < selected[0]['size_in_bytes'] <= MAX_ZIP):
        raise Problem('formula artifact is expired, unavailable, oversized or incorrectly named')
    artifact = selected[0]
    origin = artifact.get('workflow_run', {})
    if (origin.get('id') != run_id or origin.get('head_sha') != commit or
        origin.get('head_branch') != 'main' or
        origin.get('repository_id') != run.get('repository', {}).get('id') or
        origin.get('head_repository_id') != run.get('head_repository', {}).get('id') or
        type(origin.get('repository_id')) is not int or type(origin.get('head_repository_id')) is not int):
        raise Problem('formula artifact workflow/source binding differs from its producer')
    if not timestamp(job.get('started_at')) <= timestamp(artifact.get('created_at')) <= timestamp(job.get('completed_at')):
        raise Problem('formula artifact was not created within the successful current job attempt')
    files = unpack(actions.get(f'actions/artifacts/{artifact_id}/zip', binary=True), FILES)
    proof = verify_bundle(files, commit)
    proof.update(repository=REPOSITORY, runId=run_id, runAttempt=attempt, artifactId=artifact_id,
                 check=CHECK, workflow=WORKFLOW, sourceCi=source_ci)
    return files, proof


def compare_sdk(files, sdk_files, core_commit, sdk_commit):
    proof = verify_bundle(files, core_commit)
    if (not isinstance(sdk_commit, str) or not SHA.fullmatch(sdk_commit) or not isinstance(sdk_files, dict) or
        set(sdk_files) != SDK_FILES or any(type(value) is not bytes for value in sdk_files.values())):
        raise Problem('SDK formula evidence requires exact SDK source and all committed assets/proofs')
    if any(sdk_files[name] != files[name] for name in SDK_FILES):
        raise Problem('committed SDK formula bytes differ from the exact tested Core artifact')
    proof.update(sdkRepository='kelta-io/kn-sdk-web', sdkCommit=sdk_commit)
    return proof


def read_sdk(checkout, commit):
    """Read only tracked regular Git blobs at a clean exact SDK checkout, never disk overrides."""
    from pathlib import Path
    import re
    import subprocess

    if not isinstance(commit, str) or not SHA.fullmatch(commit):
        raise Problem('SDK source requires a full commit')
    root = Path(checkout).resolve()

    def git(*args, binary=False):
        try:
            value = subprocess.run(['git', '-C', str(root), *args], check=True, capture_output=True,
                                   timeout=30).stdout
            return value if binary else value.decode().strip()
        except (subprocess.SubprocessError, UnicodeDecodeError, OSError):
            raise Problem('cannot read the exact committed SDK formula source') from None

    origin = git('config', '--get', 'remote.origin.url')
    if not re.fullmatch(r'(?:https://github\.com/|git@(?:kn-sdk-web\.)?github\.com:|ssh://git@github\.com/)kelta-io/kn-sdk-web(?:\.git)?', origin):
        raise Problem('formula SDK checkout is not the expected repository')
    if git('rev-parse', 'HEAD') != commit or git('status', '--porcelain', '--untracked-files=all'):
        raise Problem('formula SDK checkout must be clean at the exact selected commit')
    prefix = 'packages/formula/wasm/'
    records = git('ls-tree', '-rz', '--full-tree', commit, '--', prefix, binary=True)
    files = {}
    for record in records.split(b'\0'):
        if not record:
            continue
        try:
            metadata, raw_path = record.decode().split('\t', 1)
            mode, kind, blob = metadata.split(' ')
            if mode != '100644' or kind != 'blob' or not SHA.fullmatch(blob) or not raw_path.startswith(prefix):
                raise ValueError()
            name = raw_path[len(prefix):]
            if name not in SDK_FILES or name in files:
                raise ValueError()
        except (ValueError, UnicodeDecodeError):
            raise Problem('SDK formula assets must be the complete tracked regular-file set') from None
        size = git('cat-file', '-s', blob)
        if not size.isdecimal() or int(size) > 64 * 1024 * 1024:
            raise Problem('SDK formula asset exceeds its bounded verification size')
        if name.endswith('.json') and int(size) > 256 * 1024:
            raise Problem('SDK formula proof exceeds its bounded verification size')
        files[name] = git('cat-file', 'blob', blob, binary=True)
    if set(files) != SDK_FILES:
        raise Problem('SDK formula source is missing committed generated assets or proofs')
    return files


def main(argv=None):
    import argparse
    import os
    from pathlib import Path
    import subprocess
    import sys
    from candidate_actions import Actions

    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--core-commit', required=True)
    parser.add_argument('--run', type=int, required=True)
    parser.add_argument('--artifact', type=int, required=True)
    parser.add_argument('--sdk-checkout', type=Path, required=True)
    parser.add_argument('--sdk-commit', required=True)
    args = parser.parse_args(argv)
    try:
        token = os.environ.get('KN_GATE_GH_TOKEN') or os.environ.get('GITHUB_TOKEN')
        if not token:
            try:
                token = subprocess.check_output(['gh', 'auth', 'token'], text=True, stderr=subprocess.DEVNULL, timeout=15).strip()
            except (subprocess.SubprocessError, OSError):
                raise Problem('formula proof requires private Core Actions read access') from None
        files, proof = read(Actions(REPOSITORY, token), args.core_commit, args.run, args.artifact)
        sdk = read_sdk(args.sdk_checkout, args.sdk_commit)
        proof.update(compare_sdk(files, sdk, args.core_commit, args.sdk_commit))
        print(json.dumps(proof, indent=2, sort_keys=True))
        return 0
    except Problem as error:
        print(f'formula proof: {error}', file=sys.stderr)
        return 1


if __name__ == '__main__':
    raise SystemExit(main())
