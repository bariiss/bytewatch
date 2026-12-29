import subprocess, threading, time, pyte
from winpty import PtyProcess
def start(cols, rows):
    p = PtyProcess.spawn([r'target\release\bytewatch.com', 'top'], dimensions=(rows, cols))
    screen = pyte.Screen(cols, rows); stream = pyte.Stream(screen); raw = []
    def read():
        while True:
            try: data = p.read(65536)
            except EOFError: return
            raw.append(data); stream.feed(data.replace('\x1b[?2026h', '').replace('\x1b[?2026l', ''))
    threading.Thread(target=read, daemon=True).start()
    return p, screen, raw
def show(screen, title): print('---', title); print('\n'.join(l.rstrip() for l in screen.display), flush=True)
p, screen, raw = start(100, 20)
load = subprocess.Popen(['curl', '-sf', '--limit-rate', '4M', '-o', 'NUL', 'https://speed.cloudflare.com/__down?bytes=40000000'])
time.sleep(8); show(screen, 'apps')
p.write('\x1b[B'); time.sleep(.5); p.write('\r'); time.sleep(1); show(screen, 'open')
p.write('\x1b'); time.sleep(.5); p.write('2'); time.sleep(1); show(screen, 'countries')
screen.resize(12, 60); p.setwinsize(12, 60); time.sleep(1.5); show(screen, 'small')
p.write('q'); time.sleep(2); print('alive', p.isalive(), 'exit', p.exitstatus, 'tail', repr(''.join(raw)[-60:]))
p, screen, raw = start(80, 20); time.sleep(3); p.write('\x03'); time.sleep(2); print('ctrl-c: alive', p.isalive(), 'exit', p.exitstatus)
