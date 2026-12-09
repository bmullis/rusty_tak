"""Authenticated local admin API probe; emits no credentials."""
import http.client, json, os, socket, ssl, sys
node, path = sys.argv[1:3]
method = sys.argv[3] if len(sys.argv) > 3 else 'GET'
body = sys.argv[4] if len(sys.argv) > 4 else None
port = 8443 if node == 'a' else 18443
root = f'/runtime/{node}/certs/files/'
ctx = ssl.create_default_context(cafile=root+'ca.pem')
ctx.load_cert_chain(root+'rt26-admin.pem', root+'rt26-admin.key', os.environ['PASS'])
conn = http.client.HTTPSConnection('127.0.0.1', port, timeout=15, context=ctx)
conn.sock = ctx.wrap_socket(socket.create_connection(('127.0.0.1', port), timeout=15), server_hostname='rt26-'+node)
conn.request(method, '/Marti/api/'+path, body, {'Content-Type':'application/json'})
response = conn.getresponse()
data = response.read().decode()
try: data = json.loads(data)
except ValueError: pass
print(json.dumps({'node':node, 'method':method, 'path':path, 'status':response.status, 'body':data}, indent=2))
conn.close()
raise SystemExit(0 if response.status < 400 else 2)
