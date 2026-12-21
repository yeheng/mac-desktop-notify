"""Launch a private instance of the packaged application. Requires a Mac desktop."""
import json
import os
from pathlib import Path
import socket
import subprocess
import tempfile
import time
import urllib.request

root = Path(__file__).resolve().parents[1]
bundle = root / 'build/MacDesktopNotify.app/Contents/MacOS'


def exercise(folder):
    with socket.socket() as sock:
        sock.bind(('127.0.0.1', 0))
        port = str(sock.getsockname()[1])
    env = {k: v for k, v in os.environ.items() if not k.startswith('NC_')}
    backend = os.getenv('NC_TOAST_BACKEND', 'gpui').lower()
    assert backend in ('gpui', 'appkit', 'island')
    env.update(HOME=str(folder), NC_TOAST_BACKEND=backend, NC_HTTP_PORT=port, NC_SOCKET='0',
               NC_SYSTEM_NOTIFICATION='off', NC_TRACE='1')
    base = 'http://127.0.0.1:' + port
    history = folder / 'history.json'
    settings = folder / 'settings.json'
    settings.write_text(json.dumps({'toast': {'style': 'macOS'}, 'followPointer': True}))
    env.update(NC_SETTINGS_PATH=str(settings), NC_HISTORY_PATH=str(history),
               NC_SCRIPTS_DIR=str(folder / 'scripts'))
    log = folder / 'app.log'

    def cli(*args, expected=0):
        run = subprocess.run([bundle / 'mdn', *args], capture_output=True, text=True,
                             timeout=12, env=env)
        assert run.returncode == expected, (args, run.returncode, run.stderr)
        return json.loads(run.stdout) if run.stdout else None

    def items():
        with urllib.request.urlopen(base + '/v1/history', timeout=3) as response:
            return json.load(response)['items']

    def launch():
        with log.open('a') as out:
            return subprocess.Popen([bundle / 'MacDesktopNotify'], env=env, stdout=out, stderr=out)

    def ready():
        for _ in range(100):
            if proc.poll() is not None:
                raise RuntimeError(log.read_text()[-1200:])
            if socket_ready(port):
                break
            time.sleep(.1)
        assert cli('status')['listening']['httpPort'] == int(port)

    proc = launch()
    try:
        ready()
        started = cli('push', '--title', '重启恢复', '--task-state', 'running')['id']
        for _ in range(60):
            if history.exists() and started in history.read_text():
                break
            time.sleep(.1)
        assert started in history.read_text()
        proc.terminate()
        proc.wait(timeout=10)
        proc = launch()
        ready()
        assert next(m for m in items() if m['id'] == started)['taskState'] == 'interrupted'
        assert cli('update', started, '--json', '{"taskState":"succeeded"}')['updated']
        cli('wrap', '--track', '--', 'sh', '-c', 'exit 7', expected=7)
        cli('wrap', '--track', '--', 'sh', '-c', 'exit 0')
        states = [m['taskState'] for m in items() if m.get('group') == 'wrap:sh']
        assert states == ['failed', 'succeeded'], states
        job = cli('push', '--title', '测试任务', '--task-state', 'running', '--timeout', '1')
        time.sleep(1.8)
        for state in ['running', 'succeeded']:
            assert cli('update', job['id'], '--json', json.dumps({'taskState': state}))['updated']
        assert not cli('update', job['id'], '--json', '{"taskState":"failed"}')['updated']
        cli('push', '--title', 'private-test-marker', '--sensitive')
        time.sleep(.8)
        assert 'private-test-marker' not in history.read_text() + json.dumps(items())
        for source in ('Codex', 'Claude Code', 'CI'):
            cli('push', '--title', '任务完成', '--source', source, '--task-state', 'succeeded')
            assert items()[-1]['source'] == source
        assert 'exit 7' not in history.read_text()
        assert history.stat().st_mode & 0o777 == 0o600
        assert cli('ask', '--title', '等待超时测试', '--action', '确认', '--wait', '1',
                   expected=4)['status'] == 'timeout'
        # Keep the replay independent of the prior task and timeout banners.
        with urllib.request.urlopen(base + '/v1/clear', data=b'{}', timeout=3) as response:
            assert json.load(response)['ok']
        time.sleep(.5)
        if os.getenv('MDN_REPLAY'):
            subprocess.run(['bash', root / 'tools/replay-toast.sh', 'all'],
                           env=dict(env, NC_URL=base), check=True, timeout=90)
        trace = log.read_text()
        assert proc.poll() is None, trace[-1200:]
        renders = trace.count('\tappkit-render\t' if backend in ('appkit', 'island') else '\trender\t')
        assert renders > 0, trace[-1200:]
        if backend in ('appkit', 'island'):
            assert '\tappkit-hide\t' in trace
            assert '\trender\t' not in trace, "duplicate GPUI banner"
        else:
            assert '\tappkit-render\t' not in trace
        print(backend, 'bundle smoke passed, render events', renders)
    finally:
        if proc.poll() is None:
            proc.terminate()
            proc.wait(timeout=10)


def socket_ready(port):
    try:
        with socket.create_connection(('127.0.0.1', int(port)), timeout=.1):
            return True
    except OSError:
        return False


if __name__ == '__main__':
    with tempfile.TemporaryDirectory() as tmp:
        exercise(Path(tmp))
