"""Every shell script runs on macOS as on Linux (.claude/docs/ci.md, Mac and Linux).

macOS ships bash 3.2 and the BSD tools. Some differences fail loudly (`mapfile`), some silently: BSD
sed matches a literal `|` for `\\|`, so a list of secrets comes out empty. This test reads the scripts,
so a Linux run catches both. Not visible here: `"${empty[@]}"` under `set -u`, an error before bash
4.4 (write `${empty[@]+"${empty[@]}"}`).
"""
import re
import subprocess
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

# (what a line must not hold, what must stand on the same line to excuse it, what to write instead)
RULES = [
    (r'\b(mapfile|readarray)\b', None, 'arr=(); while IFS= read -r line; do arr+=("$line"); done < <(…)'),
    (r'\b(declare|local|typeset) -[a-zA-Z]*[Ang]', None, 'a function with a case, or a delimited string'),
    (r'\$\{\w+(,,?|\^\^?)[^}]*\}', None, "tr '[:upper:]' '[:lower:]'"),
    (r'\[-\d+\]\}', None, '${arr[${#arr[@]}-1]}'),
    (r'\[\[ -v ', None, '[[ -n "${name+x}" ]]'),
    (r'\bshopt -s inherit_errexit\b', '|| set -o posix', 'shopt -s inherit_errexit 2>/dev/null || set -o posix'),
    (r'%\d?N\b', None, "jq -n 'now * 1000 | floor'"),
    (r'\bdate (-u )?-d\b', 'date -u -v', "jq -nr 'now + 86400 | todate'"),
    (r'\bstat -c\b', 'stat -f', 'stat -c %a … 2>/dev/null || stat -f %Lp …; a size is wc -c'),
    (r'\bsed -i ', None, 'sed -i.bak, then delete the .bak'),
    (r"""\bsed (-n )?(-e )?(['"])(?:(?!\3).)*\\[|+?]""", None, 'sed -E, with | + ? unescaped'),
    (r"""\bsed [^|]*\{[^}'"]*[a-z]\}""", None, '{p;q;}'),
    (r'\bgrep -[a-zA-Z]*P', None, 'grep -E'),
    (r'\bbase64 -d\w', None, 'base64 -d'),
    (r'\b(tac|flock|setsid|nproc|md5sum|numfmt|shuf)\b', None, 'a tool macOS has too'),
]


def problems(name, text):
    found = []
    for number, line in enumerate(text.splitlines(), 1):
        if line.lstrip().startswith('#'):
            continue
        for pattern, excuse, instead in RULES:
            if re.search(pattern, line) and not (excuse and excuse in line):
                found.append(f'{name}:{number}: {line.strip()[:120]}\n    write: {instead}')
    return found


class PortableShell(unittest.TestCase):
    def test_every_script(self):
        names = subprocess.run(['git', 'ls-files', '*.sh', 'dev'], cwd=ROOT, check=True, capture_output=True,
                               text=True).stdout.split()
        self.assertGreater(len(names), 50)
        self.assertIn('dev', names)
        found = [p for name in names if (ROOT / name).is_file() and not (ROOT / name).is_symlink()
                 for p in problems(name, (ROOT / name).read_text())]
        self.assertEqual(found, [], '\n' + '\n'.join(found))

    def test_a_crash_never_passes(self):
        # bash 3.2 ends with 0 when an unset variable stops a script that has an EXIT trap, so a probe or
        # scan could pass without having run. Its trap fails unless FINISHED was set at the end.
        names = subprocess.run(['git', 'ls-files', 'acceptance/*.sh', 'scripts/stack-origin.sh'], cwd=ROOT, check=True,
                               capture_output=True, text=True).stdout.split()
        texts = {name: (ROOT / name).read_text() for name in names if not name.endswith('/gen-certs.sh')}
        trapped = [name for name, text in texts.items() if re.search(r'^\s*trap .*EXIT', text, re.M)]
        self.assertGreater(len(trapped), 10)
        self.assertEqual([n for n in trapped if '${FINISHED:-}' not in texts[n] or 'FINISHED=1' not in texts[n]], [])

    def test_what_is_refused(self):
        for line in ['mapfile -t a < <(b)', 'declare -A M=()', 'local -a x; local -A y', 'id="${1,,}"', 'x="${a[-1]}"',
                     'shopt -s inherit_errexit', 'ms="$(date +%s%3N)"', "date -u -d '+1 day'", 'stat -c %a f',
                     "sed -i 's/a/b/' f", r"sed -n 's/^\(A\|B\)=//p'", "sed -n '/a/{p;q}'", 'grep -oP x']:
            self.assertEqual(len(problems('x.sh', line)), 1, line)

    def test_what_is_allowed(self):
        for line in ['# mapfile', 'local -a x=()', 'x="${a:-b}"', 'shopt -s inherit_errexit 2>/dev/null || set -o posix',
                     'stat -c %a "$1" 2>/dev/null || stat -f %Lp "$1"', "sed -nE 's/^(A|B)=//p'", "sed -n '/a/{p;q;}'",
                     'sed -i.bak s/a/b/ f', "date +%s", r"grep -c 'a\|b'"]:
            self.assertEqual(problems('x.sh', line), [], line)


if __name__ == '__main__':
    unittest.main()
