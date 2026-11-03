#!/usr/bin/env python3
"""Scan retained gate output, including compressed trace members, without extracting it.

Exit 1 identifies outer files to drop; exit 2 means the scan is incomplete and nothing
may leave the runner. Never print archive member names, secret values or exceptions.
"""
import gzip
import io
import os
from pathlib import Path
import stat
import sys
import zipfile

FILE_LIMIT = 128 * 1024 * 1024
TOTAL_LIMIT = 512 * 1024 * 1024
MEMBER_LIMIT = 10000
DEPTH_LIMIT = 4


class Incomplete(Exception):
    pass


class Scanner:
    def __init__(self, patterns):
        self.patterns = patterns
        self.remaining = TOTAL_LIMIT
        self.members = MEMBER_LIMIT

    def bounded_read(self, source):
        limit = min(FILE_LIMIT, self.remaining)
        value = source.read(limit + 1)
        if len(value) > limit:
            raise Incomplete()
        self.remaining -= len(value)
        return value

    def contains(self, data):
        return any(pattern in data for pattern in self.patterns)

    def inspect(self, data, depth=0):
        found = self.contains(data)
        stream = io.BytesIO(data)
        # Detect by bytes, not extension: Playwright trace.zip members are deflated.
        is_zip = zipfile.is_zipfile(stream)
        # is_zipfile need not preserve a file object's position across Python versions.
        stream.seek(0)
        if data.startswith((b'PK\x03\x04', b'PK\x05\x06', b'PK\x07\x08')) and not is_zip:
            raise Incomplete()
        if is_zip:
            if depth >= DEPTH_LIMIT:
                raise Incomplete()
            with zipfile.ZipFile(stream) as archive:
                for member in archive.infolist():
                    self.members -= 1
                    if self.members < 0 or member.flag_bits & 1:
                        raise Incomplete()
                    found = self.contains(member.filename.encode('utf-8')) or found
                    if member.is_dir():
                        continue
                    if member.file_size > min(FILE_LIMIT, self.remaining):
                        raise Incomplete()
                    with archive.open(member) as source:
                        body = self.bounded_read(source)
                    found = self.inspect(body, depth + 1) or found
        elif data.startswith(b'\x1f\x8b'):
            if depth >= DEPTH_LIMIT:
                raise Incomplete()
            with gzip.GzipFile(fileobj=stream) as source:
                body = self.bounded_read(source)
            found = self.inspect(body, depth + 1) or found
        return found

    def file(self, path):
        # Reporting a secret-bearing path would itself expose it in the scan log.
        if '\n' in str(path) or '\r' in str(path) or self.contains(os.fsencode(path)):
            raise Incomplete()
        fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
        with os.fdopen(fd, 'rb') as source:
            info = os.fstat(source.fileno())
            if not stat.S_ISREG(info.st_mode) or info.st_size > FILE_LIMIT:
                raise Incomplete()
            return self.inspect(self.bounded_read(source))


def output_files(path):
    info = path.lstat()
    if stat.S_ISLNK(info.st_mode):
        raise Incomplete()
    if stat.S_ISDIR(info.st_mode):
        for child in sorted(path.iterdir()):
            yield from output_files(child)
    elif stat.S_ISREG(info.st_mode):
        yield path
    else:
        raise Incomplete()


def main():
    try:
        if len(sys.argv) < 3:
            raise Incomplete()
        patterns = Path(sys.argv[1]).read_bytes().splitlines()
        if not patterns or any(not value for value in patterns):
            raise Incomplete()
        scanner = Scanner(patterns)
        hits = []
        for root in sys.argv[2:]:
            for path in output_files(Path(root)):
                if scanner.file(path):
                    hits.append(path)
        # Do not emit partial success/hit results if a later file was unreadable.
        for path in hits:
            print(f'secret-scan: a secret is in {path}')
        if hits:
            print(f'secret-scan: {len(hits)} file(s) hold a secret of this run', file=sys.stderr)
        return int(bool(hits))
    except Exception:
        print('secret-scan: output scan incomplete; no output may leave the runner', file=sys.stderr)
        return 2


if __name__ == '__main__':
    sys.exit(main())
