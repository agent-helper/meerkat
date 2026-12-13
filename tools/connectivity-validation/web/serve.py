#!/usr/bin/env python3
"""Loopback-only HTTPS harness. Keys never appear in URLs/logs and are not served cross-origin."""
import argparse,base64,http.server,json,pathlib,ssl
p=argparse.ArgumentParser();p.add_argument('--keys',required=True);p.add_argument('--cert',required=True);p.add_argument('--tls-key',required=True);p.add_argument('--relay',required=True);a=p.parse_args()
root=pathlib.Path(__file__).resolve().parent;keys=pathlib.Path(a.keys)
class Handler(http.server.SimpleHTTPRequestHandler):
 def __init__(self,*args,**kw):super().__init__(*args,directory=str(root),**kw)
 def end_headers(self):
  self.send_header('Cache-Control','no-store')
  self.send_header('Content-Security-Policy',"default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; connect-src 'self' "+a.relay.replace('https:','wss:')+"; base-uri 'none'; frame-ancestors 'none'")
  self.send_header('X-Content-Type-Options','nosniff');super().end_headers()
 def do_GET(self):
  if self.headers.get('Host') not in ('localhost:18766','127.0.0.1:18766'):
   self.send_error(403);return
  if self.path=='/binding-fixture':
   body=(root.parent/'fixtures/binding.json').read_bytes();self.send_response(200);self.send_header('Content-Type','application/json');self.end_headers();self.wfile.write(body);return
  if self.path.startswith('/web-config'):
   if self.headers.get('Sec-Fetch-Site') not in ('same-origin',None):self.send_error(403);return
   origin=self.headers.get('Origin')
   if origin and origin not in ('https://localhost:18766','https://127.0.0.1:18766'):self.send_error(403);return
   slot='ios' if self.path=='/web-config?slot=3' else 'client' if self.path=='/web-config?slot=2' else 'web'
   body=json.dumps({'id':json.loads((keys/'ids.json').read_text())['host'],'relay':a.relay,'secretKey':base64.b64encode((keys/slot).read_bytes()).decode()}).encode()
   self.send_response(200);self.send_header('Content-Type','application/json');self.end_headers();self.wfile.write(body)
  else:super().do_GET()
 def log_message(self,*args):pass
server=http.server.ThreadingHTTPServer(('127.0.0.1',18766),Handler)
ctx=ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER);ctx.load_cert_chain(a.cert,a.tls_key);server.socket=ctx.wrap_socket(server.socket,server_side=True)
server.serve_forever()
