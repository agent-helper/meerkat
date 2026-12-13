#!/usr/bin/env python3
"""Loopback HTTPS validation only. No cookies, CORS grants, secret URLs or logs."""
import argparse
import http.server
import pathlib
import ssl
import urllib.parse


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--cert', required=True)
    parser.add_argument('--tls-key', required=True)
    parser.add_argument('--relay', required=True)
    parser.add_argument('--port', type=int, default=19052)
    args = parser.parse_args()
    relay = urllib.parse.urlsplit(args.relay)
    if relay.scheme != 'https' or not relay.hostname or relay.username or relay.password or relay.query or relay.fragment or '?' in args.relay or '#' in args.relay:
        parser.error('explicit HTTPS relay without credentials/query/fragment required')
    root = pathlib.Path(__file__).resolve().parent
    hosts = {f'localhost:{args.port}', f'127.0.0.1:{args.port}'}
    origins = {f'https://{host}' for host in hosts}
    allowed = {'/peer-validation.html', '/peer-validation.mjs', '/src/transport.mjs', '/src/protocol.mjs', '/src/identity.mjs', '/src/pairing.mjs', '/src/desktop.mjs', '/src/resources.mjs', '/src/budget.mjs', '/pkg/meerkat_browser_probe.js', '/pkg/meerkat_browser_probe_bg.wasm'}

    class Handler(http.server.SimpleHTTPRequestHandler):
        def __init__(self, *a, **kw):
            super().__init__(*a, directory=str(root), **kw)

        def do_GET(self):
            if self.headers.get('Host') not in hosts or self.headers.get('Origin', next(iter(origins))) not in origins or self.headers.get('Sec-Fetch-Site') not in (None, 'none', 'same-origin'):
                self.send_error(403)
            elif self.path not in allowed:
                self.send_error(404)
            else:
                super().do_GET()

        def do_HEAD(self):
            self.send_error(405)

        def end_headers(self):
            self.send_header('Cache-Control', 'no-store')
            self.send_header('Referrer-Policy', 'no-referrer')
            self.send_header('Cross-Origin-Resource-Policy', 'same-origin')
            self.send_header('X-Content-Type-Options', 'nosniff')
            self.send_header('Content-Security-Policy', "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; connect-src 'self' wss://" + relay.netloc + "; base-uri 'none'; frame-ancestors 'none'; form-action 'none'")
            super().end_headers()

        def log_message(self, *_):
            pass

    server = http.server.ThreadingHTTPServer(('127.0.0.1', args.port), Handler)
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain(args.cert, args.tls_key)
    server.socket = context.wrap_socket(server.socket, server_side=True)
    server.serve_forever()


if __name__ == '__main__':
    main()
