# SPDX-License-Identifier: MIT OR Apache-2.0

import asyncio, os, select, selectors, signal, socket

async def echo(connection):
    reader, writer = await asyncio.open_connection(sock=connection, limit=2**20)
    while line := await reader.readline():
        writer.write(line.upper())
        await writer.drain()
    writer.close()
    await writer.wait_closed()

async def talk(n):
    ours, theirs = socket.socketpair()
    server = asyncio.create_task(echo(theirs))
    reader, writer = await asyncio.open_connection(sock=ours, limit=2**20)
    answers = []
    for i in range(10):
        writer.write(b"message %d from %d\n" % (i, n))
        answers.append(await reader.readline())
    big = b"x" * 300_000 + b"\n"
    writer.write(big)
    writer.write_eof()
    rest = await reader.read()
    await server
    writer.close()
    return answers[-1], rest == big.upper()

async def main():
    print(await asyncio.gather(*(talk(n) for n in range(10))))
    try:
        await asyncio.wait_for(asyncio.sleep(100), 0.05)
    except asyncio.TimeoutError:
        print("too late")
    process = await asyncio.create_subprocess_exec(
        "/usr/bin/sort", stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE)
    print(await process.communicate(b"b\na\n"), process.returncode)
    print(await asyncio.to_thread(os.getpid) == os.getpid())
    loop, got = asyncio.get_running_loop(), asyncio.Event()
    loop.add_signal_handler(signal.SIGUSR1, got.set)
    os.kill(os.getpid(), signal.SIGUSR1)
    await got.wait()
    print("signal")

asyncio.run(main())
a, b = socket.socketpair()
a.sendall(b"text")
print(type(selectors.DefaultSelector()).__name__, select.select([a, b], [a], [], 1) == ([b], [a], []))
a.settimeout(0.05)
try:
    a.recv(1)
except TimeoutError as e:
    print(e)
b.close()
