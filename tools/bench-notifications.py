"""Benchmark the release bundle in a temporary profile on a Mac desktop."""
import json
import os
from pathlib import Path
import socket
import statistics
import subprocess
import tempfile
import time
import urllib.request

app = Path(__file__).resolve().parents[1] / 'build/MacDesktopNotify.app/Contents/MacOS/MacDesktopNotify'


def usage(pid):
    cpu, rss = subprocess.check_output(['ps', '-p', str(pid), '-o', 'time=,rss='], text=True).split()
    seconds = 0
    for part in cpu.split(':'):
        seconds = seconds * 60 + float(part)
    return seconds, int(rss) / 1024


def measure(folder, count):
    with socket.socket() as sock:
        sock.bind(('127.0.0.1', 0))
        port = sock.getsockname()[1]
    settings = folder / 'settings.json'
    history = folder / 'history.json'
    settings.write_text(json.dumps({'historyLimit': count or 50, 'toast': {'style': 'macOS'}}))
    history.write_text(json.dumps({'schemaVersion': 1, 'readIds': [], 'items': [
        {'title': f'构建 {i}', 'bodyMarkdown': '**CI** passed', 'timestamp': time.time()}
        for i in range(count)]}))
    env = {k: v for k, v in os.environ.items() if not k.startswith('NC_')}
    env.update(HOME=str(folder), NC_TOAST_BACKEND='appkit', NC_HTTP_PORT=str(port), NC_SOCKET='0',
               NC_HISTORY_PATH=str(history), NC_SETTINGS_PATH=str(settings),
               NC_SYSTEM_NOTIFICATION='off', NC_TRACE='1')
    if count:
        env['NC_OPEN_HISTORY'] = '1'

    def request(path, data=None):
        body = json.dumps(data).encode() if data else None
        req = urllib.request.Request(f'http://127.0.0.1:{port}/v1/{path}', body,
                                     {'Content-Type': 'application/json'})
        with urllib.request.urlopen(req, timeout=10) as response:
            return json.load(response)

    def elapsed(start, event):
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline and proc.poll() is None:
            line = trace.readline()
            if not line:
                time.sleep(.002)
            elif line.startswith('NCTRACE\t') and f'\t{event}\t' in line:
                stamp = int(line.split('\t')[1])
                if stamp >= start:
                    return (stamp - start) / 1e6
        raise RuntimeError((event, log.read_text()[-800:]))

    log = folder / 'app.log'
    with log.open('w') as out, log.open() as trace:
        proc = subprocess.Popen([app], env=env, stdout=out, stderr=out)
        try:
            for _ in range(100):
                try:
                    status = request('status')
                    break
                except urllib.error.URLError:
                    time.sleep(.1)
            else:
                raise RuntimeError(log.read_text()[-800:])
            assert status['historyCount'] == count, status
            if count:
                elapsed(0, 'history-reload')
            time.sleep(1)
            if not count:
                before, _ = usage(proc.pid)
                start = time.monotonic()
                time.sleep(5)
                after, rss = usage(proc.pid)
                print(f'idle CPU {(after-before)*100/(time.monotonic()-start):.2f}% RSS {rss:.1f} MiB')
            samples = []
            for i in range(21):
                start = time.time_ns()
                request('push', {'group': 'bench', 'title': f'Build {i}', 'body': '**CI** passed', 'timeout': 60})
                delay = elapsed(start, 'history-reload' if count else 'appkit-render')
                if i:
                    samples.append(delay)
            assert request('status')['historyCount'] == (count or 1)
            print(f'{count:5} median {statistics.median(samples):.1f} ms p95 {sorted(samples)[18]:.1f} ms '
                  f'RSS {usage(proc.pid)[1]:.1f} MiB', flush=True)
        finally:
            proc.terminate()
            proc.wait(timeout=10)


if __name__ == '__main__':
    for size in (0, 50, 1000, 10000):
        with tempfile.TemporaryDirectory() as temp:
            measure(Path(temp), size)
