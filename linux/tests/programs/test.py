# SPDX-License-Identifier: MIT OR Apache-2.0

import json, os, queue, re, signal, sqlite3, subprocess, sys, tempfile, threading, time
from concurrent.futures import ThreadPoolExecutor

print(sys.version, sys.executable, input())
print(json.dumps({"a": [1, 2.5, None]}), re.findall(r"\w+", "one, two"), 2**200)

out = subprocess.run(["/usr/bin/sort", "-r"], input="a\nc\nb\n", capture_output=True, text=True)
print(out)
try:
    subprocess.run(["/missing"])
except FileNotFoundError as e:
    print(e)
print(subprocess.run([sys.executable, "-c", "import sys; sys.exit(5)"], close_fds=False).returncode)
try:
    subprocess.run([sys.executable, "-c", "import time; time.sleep(100)"], timeout=0.3)
except subprocess.TimeoutExpired:
    print("timeout")

with tempfile.TemporaryDirectory(dir=".") as folder:
    path = os.path.join(folder, "file")
    with open(path, "w") as f:
        f.write("text")
    print(os.listdir(folder), os.stat(path).st_size)

# Four processes add to one number, each addition in a transaction.
db = sqlite3.connect("numbers.db", timeout=60, isolation_level=None)
db.execute("create table t (n integer)")
db.execute("insert into t values (0)")
db.close()
children = []
for _ in range(4):
    pid = os.fork()
    if pid == 0:
        db = sqlite3.connect("numbers.db", timeout=60, isolation_level=None)
        for _ in range(20):
            db.execute("begin immediate")
            (n,) = db.execute("select n from t").fetchone()
            db.execute("update t set n = ?", (n + 1,))
            db.execute("commit")
        db.close()
        os._exit(0)
    children.append(pid)
print([os.waitpid(pid, 0)[1] for pid in children])
db = sqlite3.connect("numbers.db")
print(db.execute("select n from t").fetchone(), db.execute("pragma integrity_check").fetchone())
db.close()
os.remove("numbers.db")

# The same from threads, and a queue between threads.
def add(n):
    db = sqlite3.connect("threads.db", timeout=60, isolation_level=None)
    for _ in range(10):
        db.execute("begin immediate")
        db.execute("insert into t select coalesce(max(n), 0) + 1 from t")
        db.execute("commit")
    db.close()
    return n * n

db = sqlite3.connect("threads.db")
db.execute("create table t (n integer)")
with ThreadPoolExecutor(4) as pool:
    print(list(pool.map(add, range(8))))
print(db.execute("select count(*), max(n) from t").fetchone())
db.close()
os.remove("threads.db")
jobs, results = queue.Queue(3), []
def work():
    while (job := jobs.get()) is not None:
        results.append(subprocess.run(["/usr/bin/sort"], input=job, capture_output=True).stdout)
workers = [threading.Thread(target=work) for _ in range(3)]
for worker in workers:
    worker.start()
for i in range(9):
    jobs.put(b"%d\n0\n" % i)
for _ in workers:
    jobs.put(None)
for worker in workers:
    worker.join()
print(sorted(results), threading.active_count())

signal.signal(signal.SIGALRM, lambda number, frame: print("signal", number))
signal.alarm(1)
start = time.monotonic()
signal.pause()
print(0.5 < time.monotonic() - start < 5)
sys.exit(3)
