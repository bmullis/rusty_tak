"""Attempt federation TLS without a client certificate; no CoT is sent."""
import json, socket, ssl
ctx=ssl.create_default_context(cafile='/runtime/b/certs/files/ca.pem')
ctx.maximum_version=ssl.TLSVersion.TLSv1_2
result={'target':'127.0.0.1:19001','hostname':'rt26-b','client_certificate':None,'cot_sent':False}
try:
    with ctx.wrap_socket(socket.create_connection(('127.0.0.1',19001),timeout=5),server_hostname='rt26-b') as sock:
        result.update(handshake='accepted',version=sock.version())
except Exception as exc:result.update(handshake='rejected',error=type(exc).__name__+': '+str(exc))
print(json.dumps(result,indent=2))
