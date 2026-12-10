"""Local-only test forwarding for OrbStack's internal-network port behavior."""
import json
import socket
import subprocess
import threading

state = json.loads(subprocess.check_output(['docker', 'inspect', 'rt27a-db']))[0]
address = state['NetworkSettings']['Networks']['rt27a-isolated']['IPAddress']

def copy(source, target):
    try:
        while data := source.recv(65536):
            target.sendall(data)
    except OSError:
        pass
    finally:
        for stream in (source, target):
            try: stream.shutdown(socket.SHUT_RDWR)
            except OSError: pass
            stream.close()

def serve(local, remote):
    with socket.create_server(('127.0.0.1', local)) as listener:
        while True:
            client, _ = listener.accept()
            try: server = socket.create_connection((address, remote), timeout=10)
            except OSError:
                client.close()
                continue
            server.settimeout(None)
            threading.Thread(target=copy, args=(client, server), daemon=True).start()
            threading.Thread(target=copy, args=(server, client), daemon=True).start()

threading.Thread(target=serve, args=(28089,8089), daemon=True).start()
serve(29001,9001)
