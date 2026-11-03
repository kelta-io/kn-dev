"""Read candidate evidence only from successful trusted publishing workflow jobs (p2/39)."""

import io
import json
import stat
import zipfile

from candidate_actions import Actions
from candidate_ci import checkouts
from distribution import Problem, SHA

MAX_ZIP = 32 * 1024 * 1024
MAX_UNPACKED = 128 * 1024 * 1024
CONTRACTS = {
    'node': ('.github/workflows/node-candidate.yml', 'sdk-node',
             {'sdk-node.tgz', 'node-proof.json', 'source-ci-proof.json'}),
    'rust': ('.github/workflows/source-candidate.yml', 'image-candidate',
             {'image-proof.json', 'source-ci-proof.json', 'metadata/cargo-metadata.json'}),
    'web': ('.github/workflows/source-candidate.yml', 'image-candidate',
            {'image-proof.json', 'source-ci-proof.json', 'metadata/pnpm-lock.yaml'}),
}


def unpack(body: bytes, required: set[str]) -> dict[str, bytes]:
    """Never extract uploaded paths. Check physical/expanded bounds and exact membership."""
    if len(body) > MAX_ZIP:
        raise Problem('candidate artifact exceeds its download limit')
    try:
        with zipfile.ZipFile(io.BytesIO(body)) as archive:
            if len(archive.infolist()) > 16:
                raise Problem('candidate artifact has too many entries')
            files, names, total = {}, set(), 0
            for info in archive.infolist():
                name = info.filename.rstrip('/') if info.is_dir() else info.filename
                if name in names or any(part in ('', '.', '..') for part in name.split('/')):
                    raise Problem('candidate artifact contains an unsafe or duplicate path')
                names.add(name)
                mode = stat.S_IFMT(info.external_attr >> 16)
                if mode not in (0, stat.S_IFREG, stat.S_IFDIR):
                    raise Problem('candidate artifact contains links or special files')
                if info.is_dir():
                    if not any(path.startswith(name + '/') for path in required):
                        raise Problem('candidate artifact contains an unexpected directory')
                    continue
                total += info.file_size
                if total > MAX_UNPACKED or info.file_size > 64 * 1024 * 1024:
                    raise Problem('candidate artifact exceeds its expanded limit')
                if name not in required:
                    raise Problem('candidate artifact contains an unexpected file')
                if name.endswith('proof.json') and info.file_size > 256 * 1024:
                    raise Problem('candidate artifact proof exceeds its size limit')
                files[name] = archive.read(info)
            if set(files) != required:
                raise Problem('candidate artifact is missing required evidence')
            return files
    except (zipfile.BadZipFile, RuntimeError, OSError, ValueError):
        raise Problem('candidate artifact is not a valid bounded ZIP') from None


class Artifacts:
    def __init__(self, actions: Actions):
        self.actions = actions

    def read(self, kind: str, commit: str, run_id: int, artifact_id: int) -> dict[str, bytes]:
        if kind not in CONTRACTS or not SHA.fullmatch(commit):
            raise Problem('candidate artifact requires a known kind and full source commit')
        if type(run_id) is not int or type(artifact_id) is not int or min(run_id, artifact_id) < 1:
            raise Problem('candidate artifact requires positive integer run/artifact IDs')
        workflow, prefix, required = CONTRACTS[kind]
        run = self.actions.get(f'actions/runs/{run_id}')
        repo = self.actions.repo
        if (run.get('id') != run_id or run.get('repository', {}).get('full_name') != repo or
            run.get('head_repository', {}).get('full_name') != repo or
            run.get('head_branch') != 'main' or run.get('event') not in ('push', 'workflow_dispatch') or
            run.get('status') != 'completed' or run.get('conclusion') != 'success' or
            run.get('path', '').split('@', 1)[0] != workflow or
            not SHA.fullmatch(run.get('head_sha', ''))):
            raise Problem('candidate artifact requires a successful trusted main publisher run')
        if run['event'] == 'push' and run['head_sha'] != commit:
            raise Problem('candidate push source differs from workflow source')
        # Verify both the workflow implementation and selected build source remain trusted.
        self.actions.main_history(run['head_sha'])
        if commit != run['head_sha']:
            self.actions.main_history(commit)
        jobs = self.actions.pages(f'actions/runs/{run_id}/jobs', 'jobs')
        if any(job.get('status') != 'completed' or job.get('conclusion') not in ('success', 'skipped') for job in jobs):
            raise Problem('candidate publisher has unfinished or unsuccessful jobs')
        job_name = 'candidate / candidate' if kind in ('rust', 'web') and repo != 'kelta-io/kn-dev' else 'candidate'
        selected = [job for job in jobs if job.get('name') == job_name]
        if len(selected) != 1 or selected[0].get('conclusion') != 'success':
            raise Problem('candidate artifact requires the successful candidate job')
        log = self.actions.get(f"actions/jobs/{int(selected[0]['id'])}/logs", raw=True)
        if checkouts(log) != {commit}:
            raise Problem('candidate publisher actual checkout differs from selected source')
        artifacts = self.actions.pages(f'actions/runs/{run_id}/artifacts', 'artifacts')
        selected = [artifact for artifact in artifacts if artifact.get('id') == artifact_id]
        expected = f"{prefix}-{commit}-{run_id}-{run.get('run_attempt')}"
        if (len(selected) != 1 or selected[0].get('expired') is not False or
            selected[0].get('name') != expected or
            type(selected[0].get('size_in_bytes')) is not int or
            not 0 < selected[0]['size_in_bytes'] <= MAX_ZIP):
            raise Problem('candidate artifact is expired, wrong-attempt, unavailable or oversized')
        files = unpack(self.actions.get(f'actions/artifacts/{artifact_id}/zip', binary=True), required)
        try:
            proof = json.loads(files['source-ci-proof.json'])
        except (ValueError, UnicodeDecodeError):
            raise Problem('candidate artifact source proof is invalid JSON') from None
        if not isinstance(proof, dict) or proof.get('repository') != repo or proof.get('commit') != commit:
            raise Problem('candidate artifact source proof differs from selected source')
        return files
