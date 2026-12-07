"""Regression: ignored build paths must still be scanned in Git history."""
import json
from pathlib import Path
import secrets
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
TOOL = ROOT / '.tools/security/gitleaks'
PATHS = ['src/probe.txt', 'dist/probe.txt', '.tools/probe.txt',
         'target/probe.txt', 'ci-reports/probe.txt', 'src/nested/dist/probe.txt']


def main():
    with tempfile.TemporaryDirectory() as temporary:
        folder = Path(temporary)
        repo = folder / 'repo'
        subprocess.run(['git', 'init', '-q', str(repo)], check=True)
        # Random, never-valid credential fixture; never printed or published.
        synthetic = 'ghp_' + secrets.token_hex(18)
        for name in PATHS:
            path = repo / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text('synthetic_token = "' + synthetic + '"\n')
        def git(*args):
            subprocess.run(['git', '-C', str(repo), '-c', 'user.name=CI Test',
                            '-c', 'user.email=ci-test@example.invalid', *args], check=True,
                           capture_output=True)
        git('add', '.')
        git('commit', '-qm', 'Synthetic detector fixtures')
        git('rm', '-r', '.')
        git('commit', '-qm', 'Delete fixtures; history must remain scanned')
        report = folder / 'report.json'
        result = subprocess.run([str(TOOL), 'git', '--config', str(ROOT / '.gitleaks.toml'),
                                 '--redact', '--no-banner', '--log-opts=--all',
                                 '--report-format=json', '--report-path', str(report), str(repo)],
                                capture_output=True)
        assert result.returncode == 1, 'Expected committed secret detection'
        findings = json.loads(report.read_text())
        assert {item['File'] for item in findings} == set(PATHS), 'History scan skipped a tracked path'
        print('Secret-history regression passed for all six paths, including deleted files.')


if __name__ == '__main__':
    main()
