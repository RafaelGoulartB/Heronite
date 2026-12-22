"""A stand-in for GOG's servers with one native Linux game, for gog-linux-game.nix.

usage: fake-gog.py <game folder> <cert.pem> <key.pem> [port]

Serves over HTTPS what gogdl asks for to install a Linux game: the product, the
Windows build (gogdl takes the folder's name from it) and the installer, which is
a shell script followed by a ZIP with the game in data/noarch/, read in ranges.
"""

import io
import json
import os
import re
import ssl
import sys
import zipfile
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

GAME_ID = "1000000001"
FOLDER = "Native Game"


def installer(folder):
    """GOG's Linux installer: a script, then a ZIP whose offsets start at the ZIP."""
    body = io.BytesIO()
    with zipfile.ZipFile(body, "w", zipfile.ZIP_DEFLATED) as out:
        for root, _dirs, files in sorted(os.walk(folder)):
            for name in sorted(files):
                path = os.path.join(root, name)
                entry = zipfile.ZipInfo("data/noarch/" + os.path.relpath(path, folder))
                entry.compress_type = zipfile.ZIP_DEFLATED
                entry.create_system = 3
                mode = 0o755 if os.access(path, os.X_OK) else 0o644
                entry.external_attr = (0o100000 | mode) << 16
                with open(path, "rb") as file:
                    out.writestr(entry, file.read())
    return b"#!/bin/sh\n# makeself\nexit 1\n" + body.getvalue()


def main():
    folder, cert, key = sys.argv[1:4]
    port = int(sys.argv[4]) if len(sys.argv) > 4 else 443
    game = installer(folder)
    answers = {
        ("content-system.gog.com", f"/products/{GAME_ID}/os/windows/builds"): {
            "total_count": 1,
            "count": 1,
            "items": [{"build_id": "1", "generation": 2, "branch": None, "link": "https://gog-cdn-fastly.gog.com/meta"}],
        },
        ("gog-cdn-fastly.gog.com", "/meta"): {"installDirectory": FOLDER},
        ("api.gog.com", f"/products/{GAME_ID}"): {
            "id": int(GAME_ID),
            "title": FOLDER,
            "downloads": {
                "installers": [
                    {
                        "os": "linux",
                        "language": "en",
                        "version": "1.0",
                        "files": [{"downlink": f"https://api.gog.com/products/{GAME_ID}/downlink/installer/en3installer0"}],
                    }
                ]
            },
            "expanded_dlcs": [],
        },
        ("api.gog.com", f"/products/{GAME_ID}/downlink/installer/en3installer0"): {
            "downlink": "https://gog-cdn-fastly.gog.com/native_game.sh"
        },
        ("embed.gog.com", "/user/data/games"): {"owned": [int(GAME_ID)]},
    }

    class Handler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def answer(self, code, body, headers=()):
            self.send_response(code)
            for name, value in headers:
                self.send_header(name, value)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def do_GET(self):
            host = self.headers.get("Host", "").split(":")[0]
            path = self.path.split("?")[0]
            if (host, path) == ("gog-cdn-fastly.gog.com", "/native_game.sh"):
                start, end = re.fullmatch(r"bytes=(\d+)-(\d*)", self.headers["Range"]).groups()
                start = int(start)
                end = min(int(end) if end else len(game) - 1, len(game) - 1)
                self.answer(206, game[start : end + 1], [("Content-Range", f"bytes {start}-{end}/{len(game)}")])
            elif (host, path) in answers:
                self.answer(200, json.dumps(answers[host, path]).encode(), [("Content-Type", "application/json")])
            else:
                self.answer(404, b"{}")

    server = ThreadingHTTPServer(("", port), Handler)
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    tls.load_cert_chain(cert, key)
    server.socket = tls.wrap_socket(server.socket, server_side=True)
    print("fake GOG is ready", flush=True)
    server.serve_forever()


if __name__ == "__main__":
    main()
