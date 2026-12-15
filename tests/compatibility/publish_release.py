"""Exercise the release publisher with a fake `gh` and `git`; nothing reaches GitHub.

Covers the four refusal and ordering rules the publisher must keep: an existing
tag is never reused, a superseded commit never publishes, the tag is created
before the release and its assets, and the notes name the previous version.
"""
import hashlib
import json
import os
import pathlib
import stat
import subprocess
import tempfile
import unittest
import zipfile

ROOT = pathlib.Path(__file__).resolve().parents[2]
SCRIPT = ROOT / 'scripts/publish-release.sh'

CORE = 'hydra-core-linux-x86_64-musl'
GUARD = 'hydra-guard-linux-x86_64-musl'
ARCHIVE = 'hydra-linux-x86_64-musl.tar.gz'

FAKE = r'''#!/usr/bin/env python3
import json, os, re, sys, pathlib
log = pathlib.Path(os.environ['FAKE_LOG'])
args = sys.argv[1:]
with log.open('a') as stream:
    stream.write(json.dumps(args) + '\n')
tool = pathlib.Path(sys.argv[0]).name
def emit(value):
    # A plain path like `.a.b` is applied; anything else is a real jq filter,
    # which this fake does not evaluate — print the value for a filter and
    # let the script receive the full JSON of a compare.
    if '--jq' in args:
        expression = args[args.index('--jq') + 1]
        if re.fullmatch(r'(\.[A-Za-z_][A-Za-z0-9_]*)+', expression):
            for part in expression.lstrip('.').split('.'):
                value = value[part]
            print(value if not isinstance(value, (dict, list)) else json.dumps(value))
            return
        if 'compare' in args[1]:
            print('- Add farm mode\n- Simplify services')
            return
    print(value if not isinstance(value, (dict, list)) else json.dumps(value))
if tool == 'git':
    sys.exit(0)
# gh
if args[:1] == ['api']:
    query = args[1]
    if 'git/ref/tags/' in query:
        tag = query.rsplit('/', 1)[1]
        existing = os.environ.get('FAKE_EXISTING_TAGS', '').split()
        if tag in existing:
            emit({'ref': 'refs/tags/' + tag, 'object': {'sha': 'f' * 40}})
        else:
            sys.exit(1)
    elif 'git/ref/heads/main' in query:
        emit({'ref': 'refs/heads/main', 'object': {'sha': os.environ['FAKE_MAIN_SHA']}})
    elif 'matching-refs' in query:
        import re as _re
        tags = [t for t in os.environ.get('FAKE_EXISTING_TAGS', '').split() if _re.fullmatch(r'v\d+\.\d+\.\d+', t)]
        for tag in sorted(tags, key=lambda t: tuple(int(p) for p in t[1:].split('.'))):
            emit({'ref': 'refs/tags/' + tag})
    elif 'compare' in query:
        emit({'commits': [{'sha': 'b' * 40, 'commit': {'message': 'Add farm mode'}},
                          {'sha': 'c' * 40, 'commit': {'message': 'Simplify services'}}]})
    sys.exit(0)
if args[:1] == ['tag']:
    sys.exit(0)
if args[:1] == ['release']:
    # Keep the notes the release would carry; the script deletes its temp file.
    if 'create' in args and '--notes-file' in args:
        source = pathlib.Path(args[args.index('--notes-file') + 1])
        target = pathlib.Path(os.environ['FAKE_LOG']).with_name('notes.md')
        target.write_text(source.read_text())
    sys.exit(0)
sys.exit(0)
'''


class PublishRelease(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix='hydra-release-test-')
        self.addCleanup(self.temp.cleanup)
        self.directory = pathlib.Path(self.temp.name)
        self.bin = self.directory / 'bin'
        self.bin.mkdir()
        for name in ('gh', 'git'):
            path = self.bin / name
            path.write_text(FAKE)
            path.chmod(path.stat().st_mode | stat.S_IXUSR)
        self.log = self.directory / 'calls.log'
        self.artifact = self.directory / 'artifact'
        self.artifact.mkdir()
        header = b'\x7fELF\x02\x01' + b'\0' * 12 + b'\x3e\0'
        files = {CORE: header + b'core', GUARD: header + b'guard'}
        (self.artifact / CORE).write_bytes(files[CORE])
        (self.artifact / GUARD).write_bytes(files[GUARD])
        (self.artifact / 'SHA256SUMS').write_text(''.join(
            hashlib.sha256(value).hexdigest() + '  ' + name + '\n' for name, value in files.items()))
        (self.artifact / 'BUILD.txt').write_text('commit=' + 'a' * 40 + '\ntarget=x86_64-unknown-linux-musl\n')
        self.archive = self.artifact / ARCHIVE
        with zipfile.ZipFile(self.archive, 'w') as z:
            z.writestr('./' + CORE, files[CORE])
        self.sha = 'a' * 40

    def run_script(self, version, existing_tags='', main_sha=None, extra_env=None):
        env = {k: v for k, v in os.environ.items() if not k.startswith(('GH_', 'GITHUB_', 'FAKE_'))}
        env.update({
            'PATH': str(self.bin) + os.pathsep + os.environ['PATH'],
            'FAKE_LOG': str(self.log),
            'FAKE_EXISTING_TAGS': existing_tags,
            'FAKE_MAIN_SHA': main_sha or self.sha,
            'GITHUB_SHA': self.sha,
            'GITHUB_REPOSITORY': 'example/hydra',
            'GITHUB_OUTPUT': str(self.directory / 'output'),
            'GH_TOKEN': 'test-token',
        })
        env.update(extra_env or {})
        return subprocess.run(
            ['bash', str(SCRIPT), version, str(self.artifact)],
            env=env, capture_output=True, text=True, timeout=60)

    def calls(self):
        return [json.loads(line) for line in self.log.read_text().splitlines()] if self.log.exists() else []

    def test_release_refuses_existing_tag(self):
        result = self.run_script('v0.2.0', existing_tags='v0.1.0 v0.2.0')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('v0.2.0', result.stderr)
        self.assertIn('already exists', result.stderr)
        self.assertEqual([c for c in self.calls() if c[:1] in ('tag', 'release')], [])

    def test_release_refuses_superseded_commit(self):
        result = self.run_script('v0.2.0', main_sha='b' * 40)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('superseded', result.stderr)
        self.assertEqual([c for c in self.calls() if c[:1] in ('tag', 'release')], [])

    def test_release_refuses_a_malformed_version(self):
        for bad in ('0.2.0', 'v0.2', 'latest', 'v0.2.0-', 'vX.Y.Z'):
            result = self.run_script(bad)
            self.assertNotEqual(result.returncode, 0, bad)
            self.assertEqual(self.calls(), [], bad)

    def test_release_creates_tag_then_release_then_assets(self):
        result = self.run_script('v0.2.0')
        self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
        calls = self.calls()
        self.assertTrue(calls, 'the publisher made no GitHub calls; stderr: ' + result.stderr + result.stdout)
        # Each entry is [subcommand, args...]: git `tag`/`push`, gh `release`.
        # The tag is created and pushed, then the release, then the assets.
        order = [c[0] for c in calls if c[0] in ('tag', 'release')]
        # create, the archive upload, then one upload for the three loose files
        self.assertEqual(order, ['tag', 'release', 'release', 'release'])
        release_calls = [c for c in calls if c[0] == 'release']
        self.assertEqual(release_calls[0][1], 'create')
        self.assertIn('v0.2.0', release_calls[0])
        self.assertEqual(release_calls[0][-1], '--latest')
        self.assertLess(calls.index(next(c for c in calls if c[0] == 'tag')),
                        calls.index(release_calls[0]), 'the release must not be created before the tag exists')
        uploads = [c for c in release_calls if c[1] == 'upload']
        uploaded = {pathlib.Path(arg).name for c in uploads for arg in c[2:] if '/' in arg}
        self.assertEqual(uploaded, {ARCHIVE, CORE, GUARD, 'SHA256SUMS'})

    def test_release_notes_name_previous_tag_and_list_changes(self):
        result = self.run_script('v0.2.0', existing_tags='v0.1.9')
        self.assertEqual(result.returncode, 0, result.stderr)
        create = [c for c in self.calls() if c[:2] == ['release', 'create']][0]
        self.assertIn('--notes-file', create)
        # The fake gh kept a copy of the notes file for this assertion.
        notes = (self.directory / 'notes.md').read_text()
        self.assertIn('v0.2.0', notes)
        self.assertIn('since v0.1.9', notes)
        self.assertIn('Add farm mode', notes)
        self.assertIn('Simplify services', notes)
        self.assertIn(hashlib.sha256(self.archive.read_bytes()).hexdigest(), notes)
        # Secrets never reach the notes or the log.
        self.assertNotIn('test-token', notes + result.stdout + result.stderr)


if __name__ == '__main__':
    unittest.main()
