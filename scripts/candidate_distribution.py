"""Exact-source distribution construction/checking; released mode stays tag-only (p2/39)."""

import json
import re
import tempfile
from pathlib import Path

import candidate_sources as graph
import distribution as d
from candidate_node import verify as verify_node


def service_set(root: Path, phase: int = 2) -> dict[str, dict]:
    """Discover every platform image variable from the actual stack definitions."""
    names = set()
    for services in d.compose_services(root, phase).values():
        for service in services.values():
            for variable in d.IMAGE_VAR.findall(str(service.get('image', ''))):
                if not variable.startswith('KN_') or not variable.endswith('_IMAGE'):
                    raise d.Problem(f'candidate stack has an unknown image variable: {variable}')
                names.add(variable.removesuffix('_IMAGE').lower().replace('_', '-'))
    if not names:
        raise d.Problem('candidate stack declares no platform image variables')
    return {name: {'repo': d.SELF_REPO, 'path': 'kn'} if name == 'kn'
            else {'repo': f'{d.OWNER}/{name}'} for name in sorted(names)}


def runtime(service: dict, sources) -> str:
    prefix = service.get('path', '').rstrip('/')
    prefix = prefix + '/' if prefix else ''
    files = sources.files(service['repo'], service['commit'])
    if prefix + 'Cargo.toml' in files:
        return 'rust'
    if prefix + 'package.json' in files:
        return 'typescript-browser' if service['repo'] == 'kelta-io/kn-sdk-web' else 'typescript'
    raise d.Problem(f"{service['repo']}: missing source build manifest")


def artifact(sources, kind, service, reference):
    return sources.candidate_artifact(kind, service['repo'], service['commit'],
                                      reference['runId'], reference['artifactId'])


def object_of(files, name):
    try:
        obj = json.loads(files[name])
    except (KeyError, ValueError, UnicodeDecodeError):
        raise d.Problem(f'candidate artifact has invalid {name}') from None
    if not isinstance(obj, dict):
        raise d.Problem(f'candidate artifact {name} is not an object')
    return obj


def metadata_problems(lock, metadata):
    try:
        return graph.metadata_problems(lock, metadata)
    except (ValueError, KeyError, TypeError, AttributeError):
        raise d.Problem('candidate contains invalid locked Cargo metadata') from None


def check(data: dict, sources, root: Path) -> list[str]:
    problems = []
    services = data['services']
    candidate = data['candidate']
    expected = service_set(root, d.distribution_phase(data))
    if set(services) != set(expected):
        problems.append(f'candidate services differ from actual stacks: expected {sorted(expected)}')
    if set(candidate['publishers']) != set(services):
        problems.append('candidate publisher evidence must cover exactly every service')
    for name, service in services.items():
        if name in expected and (service['repo'] != expected[name]['repo'] or
                                 service.get('path', '') != expected[name].get('path', '')):
            problems.append(f'{name}: candidate repository/build context differs from the stack')
    if problems:
        return problems
    found = graph.inspect(services, sources)
    problems += found.problems
    identity = lambda rows: {name: (row['repo'], row['commit']) for name, row in rows.items()}
    if identity(found.libraries) != identity(data['libraries']):
        problems.append('candidate libraries differ from the complete recursive source graph')
    problems += d.catalog_problems(data, sources)
    problems += d.messages_problems(data, sources)
    problems += d.compose_problems(data, root)
    version = d.playwright_image_version(data['gate']['playwright'])
    if not d.acceptance_playwright(root):
        problems.append('candidate tests declare no Playwright browser version')
    for path, actual in d.acceptance_playwright(root).items():
        if actual.lstrip('=') != version:
            problems.append(f'gate.playwright differs from {path}')
    # Refuse a skewed graph before executing Cargo or downloading/pulling its artifacts.
    if problems:
        return problems
    browser = data['gate']['playwright']
    repository = d.image_name(browser).rsplit(':', 1)[0]
    digest, _ = sources.digest(repository, d.image_digest(browser))
    if digest != d.image_digest(browser):
        problems.append('candidate browser digest is unavailable')
    checked = set()
    for entry in [*services.values(), *data['libraries'].values()]:
        if 'tag' in entry and sources.peel(entry['repo'], entry['tag']) != entry['commit']:
            problems.append(f"{entry['repo']}: descriptive tag differs from the selected source")
        key = (entry['repo'], entry['commit'])
        if key not in checked and entry['repo'].split('/')[1].startswith('kn-'):
            sources.candidate_ci(entry['repo'], entry['commit'], runtime(entry, sources))
            checked.add(key)
        # Check every workspace lock, including recursively discovered library consumers.
        for path in sources.files(entry['repo'], entry['commit']):
            prefix = entry.get('path', '')
            if path.endswith('Cargo.lock') and (not prefix or path.startswith(prefix.rstrip('/') + '/')):
                manifest = path.removesuffix('Cargo.lock') + 'Cargo.toml'
                metadata = sources.cargo_metadata(entry['repo'], entry['commit'], manifest)
                problems += metadata_problems(sources.read(entry['repo'], entry['commit'], path), metadata)
    for name, service in services.items():
        kind = 'rust' if runtime(service, sources) == 'rust' else 'web'
        files = artifact(sources, kind, service, candidate['publishers'][name])
        receipt = object_of(files, 'image-proof.json')
        verified = sources.image_provenance(service['image'], service['repo'], service['commit'], candidate['platform'])
        if receipt != verified:
            problems.append(f'{name}: publisher image receipt differs from the verified OCI chain')
        if kind == 'rust':
            lock = (service.get('path', '').rstrip('/') + '/' if service.get('path') else '') + 'Cargo.lock'
            try:
                problems += metadata_problems(sources.read(service['repo'], service['commit'], lock),
                                              files['metadata/cargo-metadata.json'].decode())
            except (KeyError, ValueError, UnicodeDecodeError):
                raise d.Problem(f'{name}: invalid published Cargo metadata') from None
        else:
            lock = (service.get('path', '').rstrip('/') + '/' if service.get('path') else '') + 'pnpm-lock.yaml'
            if files.get('metadata/pnpm-lock.yaml') != (sources.read(service['repo'], service['commit'], lock) or '').encode():
                problems.append(f'{name}: published pnpm lock differs from selected source')
    sdk = data['libraries'].get('kn-sdk-web')
    if not sdk:
        problems.append('candidate requires the discovered kn-sdk-web Node source')
    else:
        reference = candidate['nodeSdk']
        files = artifact(sources, 'node', sdk, reference)
        proof = object_of(files, 'node-proof.json')
        if proof.get('repository') != sdk['repo'] or proof.get('commit') != sdk['commit'] or proof.get('dirty') is not False:
            problems.append('Node installed-package provenance differs from the selected source')
        if str(proof.get('runId')) != str(reference['runId']):
            problems.append('Node installed-package evidence belongs to a different workflow run')
        required = {'Node HTTP/PAT/ETag', 'CLI generation/check', 'strict NodeNext without DOM or React'}
        tests = proof.get('installedTests')
        if not isinstance(tests, list) or any(not isinstance(test, str) for test in tests) or not required <= set(tests):
            problems.append('Node candidate lacks required installed-package checks')
        with tempfile.TemporaryDirectory(prefix='kn-node-proof-') as temporary:
            archive = Path(temporary) / 'sdk-node.tgz'
            archive.write_bytes(files['sdk-node.tgz'])
            checksum = proof.get('checksum')
            if not isinstance(checksum, str):
                raise d.Problem('Node candidate has no archive checksum')
            verify_node(archive, sdk['commit'], checksum)
    return problems


def reference(value: str) -> dict:
    fields = value.split(':')
    if len(fields) != 2 or any(not field.isdecimal() or int(field) < 1 for field in fields):
        raise d.Problem('candidate evidence must be RUN_ID:ARTIFACT_ID')
    return {'runId': int(fields[0]), 'artifactId': int(fields[1])}


def construct(sets: dict, publishers: dict, node: dict, sources, root: Path, name='phase-2-candidate') -> dict:
    services = service_set(root)
    if set(sets) != set(services) or set(publishers) != set(services):
        raise d.Problem(f'candidate needs explicit source and publisher evidence for every service: {sorted(services)}')
    for key, service in services.items():
        if not d.SHA.fullmatch(sets[key]):
            raise d.Problem(f'{key}: candidate source must be a full commit')
        service['commit'] = sets[key]
    found = graph.inspect(services, sources)
    if found.problems:
        raise d.Problem('; '.join(found.problems))
    for key, service in services.items():
        kind = 'rust' if runtime(service, sources) == 'rust' else 'web'
        files = artifact(sources, kind, service, publishers[key])
        receipt = object_of(files, 'image-proof.json')
        image = receipt.get('image')
        if not isinstance(image, str) or not d.DIGEST.fullmatch(d.image_digest(image)):
            raise d.Problem(f'{key}: publisher did not retain an immutable image reference')
        service['image'] = image
    infrastructure, problems = d.compose_infrastructure(root, 2)
    if problems:
        raise d.Problem('; '.join(problems))
    versions = {version.lstrip('=') for version in d.acceptance_playwright(root).values()}
    if len(versions) != 1:
        raise d.Problem('candidate needs one exact Playwright version across every suite')
    baseline = root / 'distribution.yaml'
    if not baseline.is_file():
        raise d.Problem('candidate browser distribution must be declared in distribution.yaml')
    browser = d.load_file(baseline).get('gate', {}).get('playwright', '')
    distro = re.search(r':v[^-@]+-([a-z]+)@', browser)
    if not distro:
        raise d.Problem('candidate browser distribution metadata is invalid')
    tag = 'v' + versions.pop() + '-' + distro[1]
    digest, how = sources.digest('mcr.microsoft.com/playwright', tag)
    if not digest or not d.DIGEST.fullmatch(digest):
        raise d.Problem(f'candidate browser digest unavailable: {how}')
    data = {'schema': 1, 'mode': 'source-candidate', 'phase': 2, 'name': name,
            'services': services, 'libraries': found.libraries,
            'infrastructure': dict(sorted(infrastructure.items())),
            'gate': {'playwright': f'mcr.microsoft.com/playwright:{tag}@{digest}'},
            'candidate': {'platform': 'linux/amd64', 'publishers': publishers, 'nodeSdk': node}}
    problems = d.check(data, sources, root)
    if problems:
        raise d.Problem('; '.join(problems))
    return data
