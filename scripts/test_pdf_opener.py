#!/usr/bin/env python3
"""Launch local PDFs through the Linux desktop entry against a temporary library."""
import json
import os
from pathlib import Path
import signal
import sqlite3
import subprocess
import tempfile
import time


def main():
    root = Path(__file__).resolve().parents[1]
    app = root / 'build/desktop/omabib-desktop'
    with tempfile.TemporaryDirectory() as directory:
        home = Path(directory)
        db = home / 'library.db'
        env = dict(os.environ, HOME=directory, XDG_RUNTIME_DIR=directory,
                   XDG_CONFIG_HOME=str(home / 'config'), XDG_DATA_HOME=str(home / 'data'),
                   XDG_CACHE_HOME=str(home / 'cache'), QT_QPA_PLATFORM='offscreen',
                   QT_QUICK_BACKEND='software', OMABIB_DB=str(db),
                   OMABIB_SOCKET=str(home / 'service'), OMABIB_DESKTOP_SOCKET=str(home / 'ui'),
                   PATH=f"{app.parent}:{os.environ['PATH']}")
        env.pop('OMABIB_UI_DIR', None)
        files = [home / name for name in ('Članak #1.PDF', 'Second paper.pdf', 'Third.pdf')]
        for path in files:
            subprocess.run(['ps2pdf', '-', path], input=b'%!PS\nshowpage\n', check=True)

        def preview(path, queued):
            for _ in range(150):
                result = subprocess.run([app, 'ipc', 'state'], env=env, capture_output=True, timeout=5)
                if result.returncode == 0:
                    state = json.loads(result.stdout)
                    pdf = state['pdf_import']
                    if (state['opened'] and state['import_preview_open'] and pdf
                            and pdf['name'] == path.name and pdf['candidates']
                            and state['pdf_queue'] == queued):
                        return
                time.sleep(.05)
            raise AssertionError(result.stdout or result.stderr)

        with subprocess.Popen(['omabib', 'serve'], env=env) as service:
            try:
                entry = root / 'packaging/omabib.desktop'
                subprocess.run(['gio', 'launch', entry, *files[:2]], env=env, check=True)
                preview(files[0], 1)
                subprocess.run([app, files[2].as_uri()], env=env, check=True, timeout=5)
                preview(files[0], 2)
                with sqlite3.connect(db) as con:
                    assert con.execute('SELECT count(*) FROM refs').fetchone() == (0,)
                    subprocess.run([app, 'ipc', 'addPreview'], env=env, check=True)
                    preview(files[1], 1)
                    assert con.execute('SELECT count(*) FROM refs').fetchone() == (1,)
                    copy, = con.execute('SELECT path FROM attachments').fetchone()
                    assert Path(copy) != files[0] and Path(copy).read_bytes() == files[0].read_bytes()
                # Hold replies while launches flood the same connection. The window
                # must drain queued calls and finish the last search without errors.
                service.send_signal(signal.SIGSTOP)
                try:
                    for i in range(12):
                        subprocess.run([app, '--query', f'burst{i}'], env=env, check=True, timeout=5)
                finally:
                    service.send_signal(signal.SIGCONT)
                for _ in range(100):
                    state = json.loads(subprocess.check_output([app, 'ipc', 'state'], env=env, timeout=5))
                    assert not state['error'], state['error']
                    if state['query'] == 'burst11' and not state['search_pending']:
                        break
                    time.sleep(.05)
                else:
                    raise AssertionError('Queued search did not finish')
            finally:
                subprocess.run([app, '--quit'], env=env)
                service.terminate()


if __name__ == '__main__':
    main()
