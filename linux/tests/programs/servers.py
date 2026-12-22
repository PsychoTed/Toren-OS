# SPDX-License-Identifier: MIT OR Apache-2.0

import asyncio, multiprocessing.connection, os, socket, socketserver, threading

class Upper(socketserver.StreamRequestHandler):
    def handle(self):
        for line in self.rfile:
            self.wfile.write(line.upper())

class Server(socketserver.ThreadingMixIn, socketserver.UnixStreamServer):
    daemon_threads = True
    request_queue_size = 50

def ask(name, n):
    with socket.socket(socket.AF_UNIX) as s:
        s.connect(name)
        file = s.makefile("rw")
        for i in range(20):
            file.write(f"line {i} from {n}\n")
            file.flush()
            if file.readline() != f"LINE {i} FROM {n}\n":
                return 1
    return 0

def clients(name, count):
    children = []
    for n in range(count):
        child = os.fork()
        if child == 0:
            os._exit(ask(name, n))
        children.append(child)
    return [os.waitstatus_to_exitcode(os.waitpid(child, 0)[1]) for child in children]

# A thread for every client.
with Server("upper", Upper) as server:
    thread = threading.Thread(target=server.serve_forever, args=(0.01,))
    thread.start()
    print(clients("upper", 8))
    server.shutdown()
    thread.join()
os.unlink("upper")

# One thread for all of them.
async def upper(reader, writer):
    async for line in reader:
        writer.write(line.upper())
        await writer.drain()
    writer.close()

async def main():
    async with await asyncio.start_unix_server(upper, "\0upper", backlog=50) as server:
        print(server.sockets[0].getsockname())
        print(await asyncio.to_thread(clients, "\0upper", 8))
        reader, writer = await asyncio.open_unix_connection("\0upper")
        writer.write(b"last\n")
        print(await reader.readline(), writer.get_extra_info("peername"))
        writer.close()
        await writer.wait_closed()

asyncio.run(main())

# Objects, with a password.
with multiprocessing.connection.Listener("objects", authkey=b"key") as listener:
    child = os.fork()
    if child == 0:
        with multiprocessing.connection.Client("objects", authkey=b"key") as c:
            c.send({"numbers": list(range(5)), "big": b"x" * 200_000})
            os._exit(c.recv() != "thanks")
    with listener.accept() as c:
        got = c.recv()
        print(got["numbers"], len(got["big"]))
        c.send("thanks")
    print(os.waitpid(child, 0)[1])
print(os.path.exists("objects"))
try:
    ask("objects", 0)
except OSError as e:
    print(e)
