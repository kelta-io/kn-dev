#!/usr/bin/env python3
"""Build a reproducible project catalog from a committed KN source tree."""

import argparse
import json
import posixpath
from pathlib import Path, PurePosixPath
import re
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'inventory/gen'))
from feature_rows import resolve
import yaml
REPO = 'https://github.com/kelta-io/kn-dev'


def git(*args):
    return subprocess.check_output(['git', '-C', str(ROOT), *args]).decode('utf-8')


def phase_closure(number, gates, decision=None, groups=None, parity_exists=False):
    """Return the recorded phase exit, with gate and maintainer decision distinguished."""
    primary = f'reports/p{number}-gate.json'
    if any(gate['path'] == primary and gate['passed'] for gate in gates):
        return {'kind': 'gate', 'evidence': primary, 'summary': 'Committed passing phase gate.'}
    if decision is not None:
        if not all(decision.get(key) for key in ('date', 'evidence', 'summary')):
            raise ValueError(f'Invalid phase {number} closeout decision')
        if decision.get('kind') == 'gate':
            expected = {f'reports/p{number}-{group}-gate.json' for group in groups or []}
            passed = {gate['path'] for gate in gates if gate['passed']}
            if (not expected or not expected <= passed or not parity_exists
                    or decision['evidence'] != f'reports/p{number}-parity.md'):
                raise ValueError(f'Phase {number} grouped closeout requires every passing group report and its parity report')
        elif decision.get('kind') != 'decision':
            raise ValueError(f'Invalid phase {number} closeout decision')
        return decision
    return None


def build(ref):
    commit = git('rev-parse', '--verify', f'{ref}^{{commit}}').strip()
    entries = dict((line.split('\t', 1)[1], line.split(' ', 1)[0])
                   for line in git('ls-tree', '-r', commit).splitlines())
    paths = sorted(entries)
    tracked = set(paths)

    def read(path):
        content = git('show', f'{commit}:{path}')
        if entries[path] == '120000':
            target = posixpath.normpath(posixpath.join(posixpath.dirname(path), content.strip()))
            return read(target)
        return content

    def heading(path):
        return next((line[2:].strip() for line in read(path).splitlines()
                     if line.startswith('# ')), PurePosixPath(path).stem)

    def status(path):
        # Preserve ambiguity: old specs use several lifecycle conventions.
        for line in read(path).splitlines()[:30]:
            match = re.match(r'^>\s*\*\*Status:\*\*\s*(.*)', line)
            if match:
                value = match[1].lower().lstrip()
                if value.startswith(('🟡 partly', '🟡 partial', 'partly', 'partially')):
                    return 'Partial'
                if value.startswith(('✅ built', 'built')):
                    return 'Built (spec declaration)'
                if value.startswith(('⚪ draft', 'draft')):
                    return 'Draft'
                if value.startswith(('🔵 building', 'building')):
                    return 'Building'
                if value.startswith(('🟡 spec reviewed', 'spec reviewed')):
                    return 'Reviewed'
                return 'See spec'
        return 'See spec'

    phases = []
    for number in range(11):
        prefix = f'specs/p{number}/'
        index = prefix + 'README.md'
        slices = [{'title': heading(path), 'path': path, 'status': status(path)}
                  for path in paths if path.startswith(prefix) and path.endswith('.md') and path != index]
        gates = []
        for path in paths:
            if re.fullmatch(rf'reports/p{number}(?:-[a-z0-9-]+)?-gate(?:-[a-f0-9]{{12}})?\.json', path):
                data = json.loads(read(path))
                gates.append({'path': path, 'passed': data.get('passed') is True})
        closeout_path = prefix + 'closeout.json'
        decision = json.loads(read(closeout_path)) if closeout_path in tracked else None
        list_path = f'acceptance/gate/p{number}.yaml'
        groups = {}
        if decision and decision.get('kind') == 'gate' and list_path in tracked:
            groups = (yaml.safe_load(read(list_path)) or {}).get('groups') or {}
        phases.append({'number': number, 'title': heading(index) if index in tracked else 'Phase 7 — Tenant migration',
                       'slices': slices, 'gates': gates,
                       'closure': phase_closure(number, gates, decision, groups, f'reports/p{number}-parity.md' in tracked)})

    catalog_root = 'kn-core/metadata/system/'
    catalogs = []
    for path in paths:
        if path.startswith((catalog_root + 'records/', catalog_root + 'platform/')) and path.endswith('.json'):
            records = json.loads(read(path)).get('records')
            if isinstance(records, list):
                name = PurePosixPath(path).stem
                identifiers = []
                if name in ('field-types', 'components', 'event-types', 'flow-tools', 'job-types',
                            'credential-types', 'trigger-types', 'permissions', 'setting-definitions'):
                    for record in records:
                        key = record.get('key') or record.get('name')
                        if isinstance(key, str):
                            identifiers.append({'key': key, 'label': record.get('displayName') or record.get('label') or key})
                catalogs.append({'name': name, 'count': len(records), 'path': path, 'entries': identifiers})

    components = []
    for name in sorted({path.split('/')[0] for path in paths if '/' in path}):
        if name == 'kn' or name.startswith('kn-') or name in ('clock-provider', 'github-stand-in', 'acceptance', 'samples', 'compose', 'inventory', 'scripts', 'monorepo', 'schemas'):
            components.append({'name': name, 'path': name,
                               'documents': [path for path in paths if path.startswith(name + '/') and path.endswith('.md')],
                               'packages': [path for path in paths if path.startswith(name + '/') and PurePosixPath(path).name in ('Cargo.toml', 'package.json', 'Package.swift') and '/fixtures/' not in path]})

    api = []
    unparsed_api = []
    for path in paths:
        if path.startswith('kn-protocol/') and (path.startswith('kn-protocol/openapi/') or 'openapi' in PurePosixPath(path).name) and path.endswith(('.yaml', '.yml')):
            try:
                definition = yaml.safe_load(read(path))
            except yaml.YAMLError:
                unparsed_api.append(path)
                continue
            if not isinstance(definition, dict):
                continue
            for route, methods in (definition.get('paths') or {}).items():
                for method, operation in methods.items():
                    if method.lower() in ('get', 'post', 'put', 'patch', 'delete', 'head', 'options', 'trace'):
                        api.append({'method': method.upper(), 'route': route, 'path': path,
                                    'operation': operation.get('operationId') or ''})
    cli = [{'command': line.lstrip('# '), 'path': 'kn-cli/docs/commands.md'}
           for line in read('kn-cli/docs/commands.md').splitlines() if line.startswith('### kelta ')]

    inventory = resolve(read('inventory/features.yaml'), {
        PurePosixPath(path).stem: read(path) for path in paths
        if path.startswith('inventory/rows/') and path.endswith('.yaml')
    })
    distribution = yaml.safe_load(read('distribution.yaml'))
    features = [{'id': row['id'], 'name': row['name'], 'area': row['area'],
                 'status': row['status'], 'decision': row['decision'],
                 'target': row.get('target') or {}} for row in inventory]

    return {'schema': 1, 'commit': commit, 'date': git('show', '-s', '--format=%cs', commit).strip(),
            'repository': REPO, 'phases': phases, 'features': features, 'api': api, 'unparsedApi': unparsed_api, 'cli': cli,
            'distribution': {'phase': distribution.get('phase'), 'name': distribution.get('name'),
                             'platformCommit': (distribution.get('platform') or {}).get('commit'),
                             'modules': [{'name': name, 'tag': module.get('tag')}
                                         for name, module in sorted(distribution.get('modules', {}).items())]}, 'catalogs': catalogs, 'components': components,
            'operations': [{'title': heading(path), 'path': path, 'status': status(path)} for path in paths
                           if path.startswith('specs/ops/') and path.endswith('.md')],
            'collections': [PurePosixPath(path).stem for path in paths if path.startswith(catalog_root + 'collections/') and path.endswith('.json')],
            'contracts': [path for path in paths if path.startswith(('kn-protocol/openapi/', 'kn-protocol/schemas/', 'kn-protocol/asyncapi/', 'kn-protocol/wit/', 'kn-protocol/module/', 'kn-protocol/cedar/')) and path.endswith(('.yaml', '.json', '.wit', '.cedarschema'))],
            'documents': [path for path in paths if path.endswith('.md')],
            'acceptance': [path for path in paths if path.startswith('acceptance/') and path.endswith('.spec.ts')]}


def markdown(data):
    def link(path, title=None):
        return f'[{title or path}]({REPO}/blob/{data["commit"]}/{path})'

    lines = ['# Kelta Next project catalog', '', f'Source revision {data["commit"]} ({data["date"]}).', '',
             'Slice statuses are declarations from the specs. Gate evidence is tracked separately. A built slice is not a release or a passing phase gate.', '', '## Phases', '']
    for phase in data['phases']:
        lines += [f'### {phase["title"]}', '']
        if phase['closure']:
            closure = phase['closure']
            lines += [f'- Closed ({closure["kind"]}): {closure["summary"]} {link(closure["evidence"], "Evidence")}']
        lines += [f'- {link(gate["path"])} — {"passed" if gate["passed"] else "not passed"}' for gate in phase['gates']]
        if not phase['gates']:
            lines.append('- No committed gate result in this revision.')
        lines += [f'- {link(s["path"], s["title"])} — {s["status"]}' for s in phase['slices']]
        lines.append('')
    lines += ['## Pinned distribution', '', link('distribution.yaml'), '',
              f'Platform: {data["distribution"]["platformCommit"]}', '', '## Feature inventory', '']
    lines += [f'- {row["id"]}: {row["name"]} — {row["status"]} ({row["decision"]})' for row in data['features']]
    lines += ['', '## Operations specs', ''] + [f'- {link(s["path"], s["title"])} — {s["status"]}' for s in data['operations']]
    lines += ['', '## Components and packages', '']
    for component in data['components']:
        lines += [f'### {component["name"]}', ''] + [f'- {link(p)}' for p in component['packages']] + ['']
    lines += ['## Seeded catalogs', ''] + [f'- {link(c["path"], c["name"])} ({c["count"]} records)' for c in data['catalogs']]
    for catalog in data['catalogs']:
        if catalog['entries']:
            lines += ['', f'### {catalog["name"]}', ''] + [f'- `{entry["key"]}` — {entry["label"]}' for entry in catalog['entries']]
    lines += ['', '## API operations', ''] + [f'- `{op["method"]} {op["route"]}` — {link(op["path"])}' for op in data['api']]
    if data['unparsedApi']:
        lines += ['', 'Contracts with YAML parse errors (operation details unavailable):', ''] + [f'- {link(path)}' for path in data['unparsedApi']]
    lines += ['', '## CLI command index', ''] + [f'- `{command["command"]}`' for command in data['cli']]
    lines += ['', '## System collections', ''] + [f'- `{name}`' for name in data['collections']]
    for section, key in [('Protocol contracts', 'contracts'), ('Acceptance tests', 'acceptance'), ('Documentation directory', 'documents')]:
        lines += ['', f'## {section}', ''] + [f'- {link(path)}' for path in data[key]]
    return '\n'.join(lines) + '\n'


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--ref', default='HEAD', help='committed source revision (default HEAD)')
    parser.add_argument('--format', choices=('json', 'markdown'), default='markdown')
    parser.add_argument('--output', type=Path, help='output file; defaults to stdout')
    args = parser.parse_args()
    data = build(args.ref)
    content = json.dumps(data, indent=2, ensure_ascii=False) + '\n' if args.format == 'json' else markdown(data)
    if args.output:
        args.output.write_text(content, encoding='utf-8')
    else:
        sys.stdout.write(content)


if __name__ == '__main__':
    main()
