"""Resolve the historical feature inventory and individually owned row files."""

import argparse
from collections import Counter
from pathlib import Path
import re

import yaml


def resolve(base, fragments):
    rows = yaml.safe_load(base)
    if not isinstance(rows, list):
        raise ValueError('Feature inventory must contain a list of rows')
    counts = Counter(row['id'] for row in rows)
    replacements = {}
    for name, text in sorted(fragments.items()):
        row = yaml.safe_load(text)
        if not isinstance(row, dict) or row.get('id') != name:
            raise ValueError(f'Feature row file {name}.yaml must contain a mapping with id {name}')
        if counts[name] > 1:
            raise ValueError(f'Reconcile duplicate legacy rows before promoting {name}')
        replacements[name] = row
    return [replacements.get(row['id'], row) for row in rows] + [
        row for name, row in replacements.items() if name not in counts
    ]


def load(base):
    return resolve(base.read_text(encoding='utf-8'), {
        path.stem: path.read_text(encoding='utf-8')
        for path in (base.parent / 'rows').glob('*.yaml')
    })


def promote(base, row_id):
    if not re.fullmatch(r'[a-zA-Z0-9._-]+', row_id):
        raise ValueError('Invalid feature row ID')
    path = base.parent / 'rows' / f'{row_id}.yaml'
    if path.exists():
        return path
    matches = [row for row in load(base) if row['id'] == row_id]
    if len(matches) != 1:
        raise ValueError(f'Expected one legacy row for {row_id}, found {len(matches)}')
    row = matches[0]
    path.parent.mkdir(exist_ok=True)
    with path.open('x', encoding='utf-8') as out:
        yaml.safe_dump(row, out, sort_keys=False, allow_unicode=True)
    return path


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('row', help='feature row to promote to its own editable file')
    args = parser.parse_args()
    print(promote(Path(__file__).resolve().parents[1] / 'features.yaml', args.row))
